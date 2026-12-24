//! The SQLite store: opening, items, movements and valuation.

use crate::{Item, Movement, Result, StockError};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub struct Store {
    pub(crate) conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| StockError::Invalid(format!("create db dir: {e}")))?;
            }
        }
        let conn = Connection::open(path)?;
        // The app, the CLI and the MCP server may have the file open together:
        // wait for the other writer instead of failing at once.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let s = Self { conn };
        s.migrate()?;
        Ok(s)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let s = Self { conn };
        s.migrate()?;
        Ok(s)
    }

    /// Runs `work` as one write: all of it is saved, or none of it. The write
    /// lock is taken before anything is read, so a second program waits and
    /// then sees this write, instead of computing from a stale quantity. A
    /// call made inside another `write` joins the outer one.
    pub fn write<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        self.write_with(work, StockError::from)
    }

    pub(crate) fn write_with<T, E>(
        &self,
        work: impl FnOnce() -> std::result::Result<T, E>,
        db_err: impl Fn(rusqlite::Error) -> E,
    ) -> std::result::Result<T, E> {
        if !self.conn.is_autocommit() {
            return work();
        }
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(&db_err)?;
        let done = work().and_then(|v| {
            self.conn.execute_batch("COMMIT").map_err(&db_err)?;
            Ok(v)
        });
        if done.is_err() && !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
        done
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS items (
                sku TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                ean TEXT NOT NULL DEFAULT '',
                unit TEXT NOT NULL DEFAULT 'pcs',
                location TEXT NOT NULL DEFAULT 'A-01-01',
                min_stock INTEGER NOT NULL DEFAULT 0,
                qty_on_hand INTEGER NOT NULL DEFAULT 0,
                unit_cost_cents INTEGER NOT NULL DEFAULT 0,
                ekr_account TEXT NOT NULL DEFAULT '1600'
            );

            CREATE TABLE IF NOT EXISTS movements (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL,
                sku TEXT NOT NULL REFERENCES items(sku),
                kind TEXT NOT NULL,
                qty_delta INTEGER NOT NULL,
                unit_cost_cents INTEGER NOT NULL,
                location TEXT NOT NULL,
                reference TEXT NOT NULL DEFAULT '',
                storno_of INTEGER REFERENCES movements(id)
            );

            CREATE TRIGGER IF NOT EXISTS trg_movements_no_update
            BEFORE UPDATE ON movements
            BEGIN
                SELECT RAISE(ABORT, 'movements are immutable; use storno');
            END;

            CREATE TRIGGER IF NOT EXISTS trg_movements_no_delete
            BEFORE DELETE ON movements
            BEGIN
                SELECT RAISE(ABORT, 'movements are immutable; use storno');
            END;

            CREATE TABLE IF NOT EXISTS stocktakes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                started_at TEXT NOT NULL,
                committed_at TEXT,
                note TEXT NOT NULL DEFAULT ''
            );

            CREATE TABLE IF NOT EXISTS stocktake_lines (
                stocktake_id INTEGER NOT NULL REFERENCES stocktakes(id),
                sku TEXT NOT NULL REFERENCES items(sku),
                expected_qty INTEGER NOT NULL,
                counted_qty INTEGER,
                unit_cost_cents INTEGER NOT NULL,
                PRIMARY KEY (stocktake_id, sku)
            );

            CREATE TABLE IF NOT EXISTS pick_lists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source TEXT NOT NULL,
                reference TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'open',
                created_at TEXT NOT NULL,
                committed_at TEXT
            );

            CREATE TABLE IF NOT EXISTS pick_list_lines (
                pick_list_id INTEGER NOT NULL REFERENCES pick_lists(id),
                sku TEXT NOT NULL,
                qty INTEGER NOT NULL CHECK(qty > 0),
                PRIMARY KEY (pick_list_id, sku)
            );

            CREATE TABLE IF NOT EXISTS lots (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                sku TEXT NOT NULL REFERENCES items(sku),
                lot_no TEXT NOT NULL,
                expires_at TEXT NOT NULL DEFAULT '',
                qty_on_hand INTEGER NOT NULL DEFAULT 0,
                unit_cost_cents INTEGER NOT NULL DEFAULT 0,
                received_at TEXT NOT NULL,
                UNIQUE(sku, lot_no)
            );
            ",
        )?;
        self.conn.execute_batch(crate::forecast::PLANNING_TABLE)?;
        self.conn
            .execute_batch(craft_biz::bus::APPLIED_EVENTS_TABLE)?;
        Ok(())
    }

    /// Whether a bus event with this id has already changed the stock.
    pub(crate) fn bus_event_applied(&self, event_id: &str) -> Result<bool> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM bus_applied_events WHERE event_id = ?1",
                params![event_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// Records a bus event as applied. Call it in the same write as the
    /// event's changes.
    pub(crate) fn mark_bus_event_applied(&self, event_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO bus_applied_events (event_id, applied_at) VALUES (?1, ?2)",
            params![event_id, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_item(
        &self,
        sku: &str,
        name: &str,
        ean: &str,
        unit: &str,
        location: &str,
        min_stock: i64,
        ekr_account: &str,
    ) -> Result<Item> {
        let sku = sku.trim();
        let name = name.trim();
        if sku.is_empty() || name.is_empty() {
            return Err(StockError::Invalid("sku and name must not be empty".into()));
        }
        let unit = if unit.trim().is_empty() {
            "pcs"
        } else {
            unit.trim()
        };
        let location = if location.trim().is_empty() {
            "A-01-01"
        } else {
            location.trim()
        };
        let ekr = if ekr_account.trim().is_empty() {
            "1600"
        } else {
            ekr_account.trim()
        };
        if min_stock < 0 {
            return Err(StockError::Invalid("min_stock must be >= 0".into()));
        }

        self.conn.execute(
            "INSERT INTO items (sku, name, ean, unit, location, min_stock, ekr_account)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(sku) DO UPDATE SET
               name = excluded.name,
               ean = excluded.ean,
               unit = excluded.unit,
               location = excluded.location,
               min_stock = excluded.min_stock,
               ekr_account = excluded.ekr_account",
            params![sku, name, ean.trim(), unit, location, min_stock, ekr],
        )?;
        self.get_item(sku)
    }

    pub fn get_item(&self, sku: &str) -> Result<Item> {
        self.conn
            .query_row(
                "SELECT sku, name, ean, unit, location, min_stock, qty_on_hand, unit_cost_cents, ekr_account
                 FROM items WHERE sku = ?1",
                params![sku.trim()],
                |r| {
                    Ok(Item {
                        sku: r.get(0)?,
                        name: r.get(1)?,
                        ean: r.get(2)?,
                        unit: r.get(3)?,
                        location: r.get(4)?,
                        min_stock: r.get(5)?,
                        qty_on_hand: r.get(6)?,
                        unit_cost_cents: r.get(7)?,
                        ekr_account: r.get(8)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StockError::NotFound(format!("sku '{sku}'")))
    }

    pub fn find_by_code(&self, code: &str) -> Result<Item> {
        let trimmed = code.trim();
        if trimmed.is_empty() {
            return Err(StockError::Invalid(
                "barcode/sku code must not be empty".into(),
            ));
        }
        self.conn
            .query_row(
                "SELECT sku, name, ean, unit, location, min_stock, qty_on_hand, unit_cost_cents, ekr_account
                 FROM items WHERE sku = ?1 OR (ean != '' AND ean = ?1) LIMIT 1",
                params![trimmed],
                |r| {
                    Ok(Item {
                        sku: r.get(0)?,
                        name: r.get(1)?,
                        ean: r.get(2)?,
                        unit: r.get(3)?,
                        location: r.get(4)?,
                        min_stock: r.get(5)?,
                        qty_on_hand: r.get(6)?,
                        unit_cost_cents: r.get(7)?,
                        ekr_account: r.get(8)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StockError::NotFound(format!("code '{trimmed}'")))
    }

    pub fn list_items(&self) -> Result<Vec<Item>> {
        let mut stmt = self.conn.prepare(
            "SELECT sku, name, ean, unit, location, min_stock, qty_on_hand, unit_cost_cents, ekr_account
             FROM items ORDER BY sku ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Item {
                sku: r.get(0)?,
                name: r.get(1)?,
                ean: r.get(2)?,
                unit: r.get(3)?,
                location: r.get(4)?,
                min_stock: r.get(5)?,
                qty_on_hand: r.get(6)?,
                unit_cost_cents: r.get(7)?,
                ekr_account: r.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Wareneingang: adds quantity and updates moving-average unit cost in integer cents.
    pub fn receive(
        &self,
        sku: &str,
        qty: i64,
        unit_cost_cents: i64,
        reference: &str,
    ) -> Result<Movement> {
        if qty <= 0 {
            return Err(StockError::Invalid("receive qty must be > 0".into()));
        }
        if unit_cost_cents < 0 {
            return Err(StockError::Invalid("unit_cost_cents must be >= 0".into()));
        }
        self.write(|| {
            let item = self.get_item(sku)?;
            let new_qty = item.qty_on_hand + qty;
            let new_avg = average_after(&item, qty, unit_cost_cents);

            let now = Utc::now().to_rfc3339();
            self.conn.execute(
                "UPDATE items SET qty_on_hand = ?1, unit_cost_cents = ?2 WHERE sku = ?3",
                params![new_qty, new_avg, item.sku],
            )?;
            self.conn.execute(
                "INSERT INTO movements (created_at, sku, kind, qty_delta, unit_cost_cents, location, reference)
                 VALUES (?1, ?2, 'GoodsIn', ?3, ?4, ?5, ?6)",
                params![now, item.sku, qty, unit_cost_cents, item.location, reference.trim()],
            )?;
            let id = self.conn.last_insert_rowid();
            self.get_movement(id)
        })
    }

    /// Warenausgang: deducts quantity at current moving-average cost.
    pub fn issue(&self, sku: &str, qty: i64, reference: &str) -> Result<Movement> {
        if qty <= 0 {
            return Err(StockError::Invalid("issue qty must be > 0".into()));
        }
        self.write(|| {
            let item = self.get_item(sku)?;
            if item.qty_on_hand < qty {
                return Err(StockError::InsufficientStock {
                    sku: item.sku,
                    have: item.qty_on_hand,
                    need: qty,
                });
            }
            let new_qty = item.qty_on_hand - qty;
            let now = Utc::now().to_rfc3339();
            self.conn.execute(
                "UPDATE items SET qty_on_hand = ?1 WHERE sku = ?2",
                params![new_qty, item.sku],
            )?;
            self.conn.execute(
                "INSERT INTO movements (created_at, sku, kind, qty_delta, unit_cost_cents, location, reference)
                 VALUES (?1, ?2, 'GoodsOut', ?3, ?4, ?5, ?6)",
                params![now, item.sku, -qty, item.unit_cost_cents, item.location, reference.trim()],
            )?;
            let id = self.conn.last_insert_rowid();
            self.get_movement(id)
        })
    }

    /// Umlagerung: moves item to a new bin location and logs a 0-delta Transfer event.
    pub fn transfer(&self, sku: &str, to_location: &str, reference: &str) -> Result<Movement> {
        let to_loc = to_location.trim();
        if to_loc.is_empty() {
            return Err(StockError::Invalid("to_location must not be empty".into()));
        }
        self.write(|| {
            let item = self.get_item(sku)?;
            let now = Utc::now().to_rfc3339();
            self.conn.execute(
                "UPDATE items SET location = ?1 WHERE sku = ?2",
                params![to_loc, item.sku],
            )?;
            let note = if reference.trim().is_empty() {
                format!("{} -> {to_loc}", item.location)
            } else {
                format!("{} -> {to_loc} ({})", item.location, reference.trim())
            };
            self.conn.execute(
                "INSERT INTO movements (created_at, sku, kind, qty_delta, unit_cost_cents, location, reference)
                 VALUES (?1, ?2, 'Transfer', 0, ?3, ?4, ?5)",
                params![now, item.sku, item.unit_cost_cents, to_loc, note],
            )?;
            let id = self.conn.last_insert_rowid();
            self.get_movement(id)
        })
    }

    /// Reverses a movement via a linked Storno row (original row stays untouched).
    pub fn storno(&self, movement_id: i64, reason: &str) -> Result<Movement> {
        self.write(|| self.storno_in_write(movement_id, reason))
    }

    fn storno_in_write(&self, movement_id: i64, reason: &str) -> Result<Movement> {
        let orig = self.get_movement(movement_id)?;
        if orig.storno_of.is_some() {
            return Err(StockError::Invalid("cannot storno a storno entry".into()));
        }
        if orig.stornoed {
            return Err(StockError::Invalid(format!(
                "movement #{movement_id} already stornoed"
            )));
        }
        let item = self.get_item(&orig.sku)?;
        let rev_delta = -orig.qty_delta;
        let new_qty = item.qty_on_hand + rev_delta;
        if new_qty < 0 {
            return Err(StockError::InsufficientStock {
                sku: item.sku,
                have: item.qty_on_hand,
                need: -rev_delta,
            });
        }
        let now = Utc::now().to_rfc3339();
        let ref_text = if reason.trim().is_empty() {
            format!("Storno #{movement_id}")
        } else {
            format!("Storno #{movement_id}: {}", reason.trim())
        };
        // Taking back a receipt or an issue also takes its value back, so the
        // average cost is what it would be had the movement never happened.
        let new_avg = match orig.kind.as_str() {
            "GoodsIn" | "GoodsOut" => average_after(&item, rev_delta, orig.unit_cost_cents),
            _ => item.unit_cost_cents,
        };
        self.conn.execute(
            "UPDATE items SET qty_on_hand = ?1, unit_cost_cents = ?2 WHERE sku = ?3",
            params![new_qty, new_avg, item.sku],
        )?;
        self.conn.execute(
            "INSERT INTO movements (created_at, sku, kind, qty_delta, unit_cost_cents, location, reference, storno_of)
             VALUES (?1, ?2, 'Storno', ?3, ?4, ?5, ?6, ?7)",
            params![now, item.sku, rev_delta, orig.unit_cost_cents, orig.location, ref_text, movement_id],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_movement(id)
    }

    pub fn get_movement(&self, id: i64) -> Result<Movement> {
        self.conn
            .query_row(
                "SELECT m.id, m.created_at, m.sku, m.kind, m.qty_delta, m.unit_cost_cents, m.location, m.reference, m.storno_of,
                        EXISTS(SELECT 1 FROM movements s WHERE s.storno_of = m.id) AS stornoed
                 FROM movements m WHERE m.id = ?1",
                params![id],
                |r| {
                    Ok(Movement {
                        id: r.get(0)?,
                        created_at: r.get(1)?,
                        sku: r.get(2)?,
                        kind: r.get(3)?,
                        qty_delta: r.get(4)?,
                        unit_cost_cents: r.get(5)?,
                        location: r.get(6)?,
                        reference: r.get(7)?,
                        storno_of: r.get(8)?,
                        stornoed: r.get::<_, i64>(9)? != 0,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StockError::NotFound(format!("movement #{id}")))
    }

    pub fn list_movements(&self, limit: i64) -> Result<Vec<Movement>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.created_at, m.sku, m.kind, m.qty_delta, m.unit_cost_cents, m.location, m.reference, m.storno_of,
                    EXISTS(SELECT 1 FROM movements s WHERE s.storno_of = m.id) AS stornoed
             FROM movements m ORDER BY m.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.max(1)], |r| {
            Ok(Movement {
                id: r.get(0)?,
                created_at: r.get(1)?,
                sku: r.get(2)?,
                kind: r.get(3)?,
                qty_delta: r.get(4)?,
                unit_cost_cents: r.get(5)?,
                location: r.get(6)?,
                reference: r.get(7)?,
                storno_of: r.get(8)?,
                stornoed: r.get::<_, i64>(9)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn low_alerts(&self) -> Result<Vec<Item>> {
        let mut stmt = self.conn.prepare(
            "SELECT sku, name, ean, unit, location, min_stock, qty_on_hand, unit_cost_cents, ekr_account
             FROM items WHERE qty_on_hand <= min_stock AND min_stock > 0 ORDER BY (min_stock - qty_on_hand) DESC, sku ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Item {
                sku: r.get(0)?,
                name: r.get(1)?,
                ean: r.get(2)?,
                unit: r.get(3)?,
                location: r.get(4)?,
                min_stock: r.get(5)?,
                qty_on_hand: r.get(6)?,
                unit_cost_cents: r.get(7)?,
                ekr_account: r.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn total_valuation_cents(&self) -> Result<i64> {
        let total: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(qty_on_hand * unit_cost_cents), 0) FROM items",
            [],
            |r| r.get(0),
        )?;
        Ok(total)
    }
}

/// Average unit cost after `qty_delta` units worth `unit_cost_cents` each
/// enter (positive) or leave (negative) the stock. With nothing left, or when
/// rounding has used up the value, the current average stays.
fn average_after(item: &Item, qty_delta: i64, unit_cost_cents: i64) -> i64 {
    let new_qty = item.qty_on_hand + qty_delta;
    let value = item.qty_on_hand * item.unit_cost_cents + qty_delta * unit_cost_cents;
    if new_qty > 0 && value >= 0 {
        value / new_qty
    } else if item.qty_on_hand == 0 && qty_delta > 0 {
        unit_cost_cents
    } else {
        item.unit_cost_cents
    }
}
