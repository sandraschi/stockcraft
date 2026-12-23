//! Days of cover: how fast each item sells, how long the stock lasts, when to
//! order and how much. Arithmetic on the movement ledger; nothing is guessed.

use crate::{Result, StockError, Store};
use chrono::{Duration, NaiveDate};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) const PLANNING_TABLE: &str = "CREATE TABLE IF NOT EXISTS item_planning (
    sku TEXT PRIMARY KEY REFERENCES items(sku),
    lead_time_days INTEGER NOT NULL,
    pack_size INTEGER NOT NULL,
    supplier TEXT NOT NULL DEFAULT '',
    cover_days INTEGER NOT NULL,
    safety_days INTEGER NOT NULL,
    purpose TEXT NOT NULL DEFAULT 'sale',
    item_group TEXT NOT NULL DEFAULT ''
)";

/// What an item is kept for. Only the demand of `sale` items is forecast from
/// sales alone; parts and consumables will also follow planned jobs.
pub const PURPOSES: [&str; 3] = ["sale", "part", "consumable"];

/// The short window of the sales rate, in days, and the long one.
const SHORT_WINDOW: i64 = 28;
const LONG_WINDOW: i64 = 90;
/// With fewer days in stock than this, the short window says too little.
const MIN_DAYS_FOR_SHORT_WINDOW: i64 = 7;
/// "Order soon" means the order date is within this many days.
const SOON_DAYS: i64 = 7;

/// How an item is reordered. Every item has these; unset ones are the defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Planning {
    pub sku: String,
    /// Days from ordering to goods on the shelf.
    pub lead_time_days: i64,
    /// Orders are multiples of this.
    pub pack_size: i64,
    pub supplier: String,
    /// How many days of sales one order should cover.
    pub cover_days: i64,
    /// Extra days of stock kept against surprises.
    pub safety_days: i64,
    pub purpose: String,
    pub group: String,
}

impl Planning {
    fn defaults(sku: &str) -> Self {
        Self {
            sku: sku.to_string(),
            lead_time_days: 7,
            pack_size: 1,
            supplier: String::new(),
            cover_days: 30,
            safety_days: 5,
            purpose: "sale".into(),
            group: String::new(),
        }
    }
}

/// One item's outlook.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForecastLine {
    pub sku: String,
    pub name: String,
    pub qty_on_hand: i64,
    /// Units sold in the window the rate was taken from.
    pub sold: i64,
    /// Days of that window on which the item was in stock.
    pub days_in_stock: i64,
    pub window_days: i64,
    /// Units sold per day in stock, times 1000.
    pub daily_rate_milli: i64,
    pub days_of_cover: Option<i64>,
    pub runs_out_on: Option<String>,
    pub order_by: Option<String>,
    /// Units to order now, a multiple of the pack size; 0 when nothing is due.
    pub proposed_qty: i64,
    /// out, order_now, order_soon, fine, no_sales, or too_new (in stock on
    /// fewer than 7 days, so there is no rate yet).
    pub status: String,
    pub planning: Planning,
}

impl Store {
    pub fn planning(&self, sku: &str) -> Result<Planning> {
        let item = self.get_item(sku)?;
        let stored = self
            .conn
            .query_row(
                "SELECT lead_time_days, pack_size, supplier, cover_days, safety_days, purpose, item_group
                 FROM item_planning WHERE sku = ?1",
                params![item.sku],
                |r| {
                    Ok(Planning {
                        sku: item.sku.clone(),
                        lead_time_days: r.get(0)?,
                        pack_size: r.get(1)?,
                        supplier: r.get(2)?,
                        cover_days: r.get(3)?,
                        safety_days: r.get(4)?,
                        purpose: r.get(5)?,
                        group: r.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(stored.unwrap_or_else(|| Planning::defaults(&item.sku)))
    }

    pub fn set_planning(&self, p: &Planning) -> Result<Planning> {
        let item = self.get_item(&p.sku)?;
        if p.lead_time_days < 0 || p.safety_days < 0 {
            return Err(StockError::Invalid(
                "lead_time_days and safety_days must be 0 or more".into(),
            ));
        }
        if p.pack_size < 1 || p.cover_days < 1 {
            return Err(StockError::Invalid(
                "pack_size and cover_days must be 1 or more".into(),
            ));
        }
        if !PURPOSES.contains(&p.purpose.as_str()) {
            return Err(StockError::Invalid(format!(
                "purpose '{}' must be one of: {}",
                p.purpose,
                PURPOSES.join(", ")
            )));
        }
        self.conn.execute(
            "INSERT INTO item_planning
               (sku, lead_time_days, pack_size, supplier, cover_days, safety_days, purpose, item_group)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(sku) DO UPDATE SET
               lead_time_days = excluded.lead_time_days, pack_size = excluded.pack_size,
               supplier = excluded.supplier, cover_days = excluded.cover_days,
               safety_days = excluded.safety_days, purpose = excluded.purpose,
               item_group = excluded.item_group",
            params![
                item.sku,
                p.lead_time_days,
                p.pack_size,
                p.supplier.trim(),
                p.cover_days,
                p.safety_days,
                p.purpose,
                p.group.trim()
            ],
        )?;
        self.planning(&item.sku)
    }

    /// The outlook of one item, or of all, most urgent first. `today` is the
    /// last day of the history; days are UTC dates, as in the ledger.
    pub fn forecast(&self, today: NaiveDate, sku: Option<&str>) -> Result<Vec<ForecastLine>> {
        let items = match sku {
            Some(s) => vec![self.get_item(s)?],
            None => self.list_items()?,
        };
        let mut lines = Vec::with_capacity(items.len());
        for item in items {
            let planning = self.planning(&item.sku)?;
            let days = self.daily_history(&item.sku, today)?;
            lines.push(outlook(
                &item.sku,
                &item.name,
                item.qty_on_hand,
                item.min_stock,
                planning,
                &days,
                today,
            ));
        }
        lines.sort_by(|a, b| {
            (rank(&a.status), &a.order_by, &a.sku).cmp(&(rank(&b.status), &b.order_by, &b.sku))
        });
        Ok(lines)
    }

    /// Per day of the long window: the net change of the quantity and the
    /// units sold. Reversed issues and their reversals are not sales.
    fn daily_history(&self, sku: &str, today: NaiveDate) -> Result<BTreeMap<NaiveDate, Day>> {
        let first = today - Duration::days(LONG_WINDOW - 1);
        let mut stmt = self.conn.prepare(
            "SELECT substr(m.created_at, 1, 10), m.kind, m.qty_delta,
                    EXISTS(SELECT 1 FROM movements s WHERE s.storno_of = m.id)
             FROM movements m
             WHERE m.sku = ?1 AND substr(m.created_at, 1, 10) >= ?2",
        )?;
        let rows = stmt.query_map(params![sku, first.to_string()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)? != 0,
            ))
        })?;
        let mut days: BTreeMap<NaiveDate, Day> = BTreeMap::new();
        for row in rows {
            let (date, kind, delta, reversed) = row?;
            let Ok(date) = NaiveDate::parse_from_str(&date, "%Y-%m-%d") else {
                continue;
            };
            let day = days.entry(date).or_default();
            day.net += delta;
            if kind == "GoodsOut" && !reversed {
                day.sold += -delta;
            }
        }
        Ok(days)
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct Day {
    net: i64,
    sold: i64,
}

/// Units sold and days in stock over the last `window` days, walking the
/// quantity back from what is on hand today.
fn window_totals(
    days: &BTreeMap<NaiveDate, Day>,
    on_hand: i64,
    today: NaiveDate,
) -> [(i64, i64); 2] {
    let mut end_of_day = on_hand;
    let mut short = (0, 0);
    let mut long = (0, 0);
    for back in 0..LONG_WINDOW {
        let date = today - Duration::days(back);
        let day = days.get(&date).copied().unwrap_or_default();
        let start_of_day = end_of_day - day.net;
        // A day on which nothing could be sold says nothing about demand.
        let in_stock = start_of_day > 0 || end_of_day > 0 || day.sold > 0;
        if in_stock {
            long = (long.0 + day.sold, long.1 + 1);
            if back < SHORT_WINDOW {
                short = (short.0 + day.sold, short.1 + 1);
            }
        }
        end_of_day = start_of_day;
    }
    [short, long]
}

fn outlook(
    sku: &str,
    name: &str,
    on_hand: i64,
    min_stock: i64,
    planning: Planning,
    days: &BTreeMap<NaiveDate, Day>,
    today: NaiveDate,
) -> ForecastLine {
    let [short, long] = window_totals(days, on_hand, today);
    let ((sold, days_in_stock), window_days) = if short.1 >= MIN_DAYS_FOR_SHORT_WINDOW {
        (short, SHORT_WINDOW)
    } else {
        (long, LONG_WINDOW)
    };
    // A few days of history give no rate: one busy first day would order
    // for months.
    let known = days_in_stock >= MIN_DAYS_FOR_SHORT_WINDOW;
    let rate = if known {
        sold * 1000 / days_in_stock
    } else {
        0
    };
    let cover = (rate > 0).then(|| on_hand.max(0) * 1000 / rate);
    let order_in = cover.map(|c| c - planning.lead_time_days - planning.safety_days);
    let status = match (rate, order_in) {
        _ if !known && on_hand > 0 => "too_new",
        (0, _) if on_hand <= 0 && min_stock > 0 => "out",
        (0, _) => "no_sales",
        _ if on_hand <= 0 => "out",
        (_, Some(d)) if d <= 0 => "order_now",
        (_, Some(d)) if d <= SOON_DAYS => "order_soon",
        _ => "fine",
    };
    let due = matches!(status, "out" | "order_now" | "order_soon");
    let proposed_qty = if due && rate > 0 {
        let wanted = (rate * (planning.lead_time_days + planning.cover_days) + 999) / 1000;
        let short_by = (wanted - on_hand.max(0)).max(0);
        (short_by + planning.pack_size - 1) / planning.pack_size * planning.pack_size
    } else {
        0
    };
    let date_in = |d: i64| (today + Duration::days(d)).to_string();
    ForecastLine {
        sku: sku.to_string(),
        name: name.to_string(),
        qty_on_hand: on_hand,
        sold,
        days_in_stock,
        window_days,
        daily_rate_milli: rate,
        days_of_cover: cover,
        runs_out_on: cover.map(date_in),
        order_by: order_in.map(|d| date_in(d.max(0))),
        proposed_qty,
        status: status.to_string(),
        planning,
    }
}

fn rank(status: &str) -> u8 {
    match status {
        "out" => 0,
        "order_now" => 1,
        "order_soon" => 2,
        "fine" => 3,
        _ => 4,
    }
}
