//! Commands: one registry for the CLI, the MCP server and the app.

use crate::inbox::inbox_drain;
use crate::{PickLineInput, Result, StockError, Store, APP, VERSION};
use craft_biz::bus::Bus;
use serde_json::{json, Value};

pub struct Ctx<'a> {
    pub store: &'a Store,
    pub bus: Option<&'a Bus>,
}

#[derive(Debug, Clone)]
pub enum Command {
    Status,
    SeedDemo,
    ListItems,
    ItemUpsert {
        sku: String,
        name: String,
        ean: String,
        unit: String,
        location: String,
        min_stock: i64,
        ekr_account: String,
    },
    Receive {
        sku: String,
        qty: i64,
        unit_cost_cents: i64,
        reference: String,
    },
    Issue {
        sku: String,
        qty: i64,
        reference: String,
    },
    Transfer {
        sku: String,
        to_location: String,
        reference: String,
    },
    Storno {
        movement_id: i64,
        reason: String,
    },
    Movements {
        limit: i64,
    },
    LowAlerts,
    Valuation,
    InventurStart {
        note: String,
    },
    InventurCount {
        stocktake_id: i64,
        sku: String,
        counted_qty: i64,
    },
    InventurCommit {
        stocktake_id: i64,
    },
    PickCreate {
        source: String,
        reference: String,
        lines: Vec<PickLineInput>,
    },
    PickList,
    PickCommit {
        pick_list_id: i64,
    },
    ExportCsv,
    ImportCsv {
        csv: String,
    },
    InboxDrain,
    LotReceive {
        sku: String,
        qty: i64,
        unit_cost_cents: i64,
        lot_no: String,
        expires_at: String,
        reference: String,
    },
    Lots {
        sku: Option<String>,
    },
    ExpiringLots {
        within_days: i64,
    },
    Writedown {
        sku: String,
        new_cost_cents: i64,
        reason: String,
    },
    ReorderPlan {
        emit_bus: bool,
    },
    /// Days of cover and order dates, for one item or all.
    Forecast {
        sku: Option<String>,
    },
    /// Reads an item's reorder settings; fields that are given are changed first.
    ItemPlanning {
        sku: String,
        lead_time_days: Option<i64>,
        pack_size: Option<i64>,
        supplier: Option<String>,
        cover_days: Option<i64>,
        safety_days: Option<i64>,
        purpose: Option<String>,
        group: Option<String>,
    },
    /// Public holidays and shopping seasons of a country and year.
    Calendar {
        country: String,
        year: Option<i32>,
    },
    Scan {
        code: String,
        action: String,
        qty: i64,
        unit_cost_cents: Option<i64>,
        reference: String,
    },
}

fn req_str(args: &Value, key: &str) -> Result<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| StockError::Invalid(format!("missing string field '{key}'")))
}

fn opt_str(args: &Value, key: &str, default: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_string()
}

fn opt_text(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_string)
}

fn req_i64(args: &Value, key: &str) -> Result<i64> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| StockError::Invalid(format!("missing integer field '{key}'")))
}

impl Command {
    pub fn from_tool(tool_name: &str, args: &Value) -> Result<Self> {
        match tool_name {
            "stock_status" => Ok(Self::Status),
            "stock_seed" => Ok(Self::SeedDemo),
            "stock_list" => Ok(Self::ListItems),
            "stock_item_upsert" => Ok(Self::ItemUpsert {
                sku: req_str(args, "sku")?,
                name: req_str(args, "name")?,
                ean: opt_str(args, "ean", ""),
                unit: opt_str(args, "unit", "pcs"),
                location: opt_str(args, "location", "A-01-01"),
                min_stock: args.get("min_stock").and_then(Value::as_i64).unwrap_or(0),
                ekr_account: opt_str(args, "ekr_account", "1600"),
            }),
            "stock_receive" => Ok(Self::Receive {
                sku: req_str(args, "sku")?,
                qty: req_i64(args, "qty")?,
                unit_cost_cents: req_i64(args, "unit_cost_cents")?,
                reference: opt_str(args, "reference", ""),
            }),
            "stock_issue" => Ok(Self::Issue {
                sku: req_str(args, "sku")?,
                qty: req_i64(args, "qty")?,
                reference: opt_str(args, "reference", ""),
            }),
            "stock_transfer" => Ok(Self::Transfer {
                sku: req_str(args, "sku")?,
                to_location: req_str(args, "to_location")?,
                reference: opt_str(args, "reference", ""),
            }),
            "stock_storno" => Ok(Self::Storno {
                movement_id: req_i64(args, "movement_id")?,
                reason: opt_str(args, "reason", ""),
            }),
            "stock_movements" => Ok(Self::Movements {
                limit: args.get("limit").and_then(Value::as_i64).unwrap_or(25),
            }),
            "stock_low_alerts" => Ok(Self::LowAlerts),
            "stock_valuation" => Ok(Self::Valuation),
            "stock_inventur_start" => Ok(Self::InventurStart {
                note: opt_str(args, "note", "Inventur"),
            }),
            "stock_inventur_count" => Ok(Self::InventurCount {
                stocktake_id: req_i64(args, "stocktake_id")?,
                sku: req_str(args, "sku")?,
                counted_qty: req_i64(args, "counted_qty")?,
            }),
            "stock_inventur_commit" => Ok(Self::InventurCommit {
                stocktake_id: req_i64(args, "stocktake_id")?,
            }),
            "stock_pick_create" => {
                let raw_lines = args
                    .get("lines")
                    .and_then(Value::as_array)
                    .ok_or_else(|| StockError::Invalid("missing array field 'lines'".into()))?;
                let mut lines = Vec::with_capacity(raw_lines.len());
                for row in raw_lines {
                    lines.push(PickLineInput {
                        sku: req_str(row, "sku")?,
                        qty: req_i64(row, "qty")?,
                    });
                }
                Ok(Self::PickCreate {
                    source: opt_str(args, "source", "manual"),
                    reference: req_str(args, "reference")?,
                    lines,
                })
            }
            "stock_pick_list" => Ok(Self::PickList),
            "stock_pick_commit" => Ok(Self::PickCommit {
                pick_list_id: req_i64(args, "pick_list_id")?,
            }),
            "stock_export_csv" => Ok(Self::ExportCsv),
            "stock_import_csv" => Ok(Self::ImportCsv {
                csv: req_str(args, "csv")?,
            }),
            "stock_inbox_drain" => Ok(Self::InboxDrain),
            "stock_lot_receive" => Ok(Self::LotReceive {
                sku: req_str(args, "sku")?,
                qty: req_i64(args, "qty")?,
                unit_cost_cents: req_i64(args, "unit_cost_cents")?,
                lot_no: req_str(args, "lot_no")?,
                expires_at: opt_str(args, "expires_at", ""),
                reference: opt_str(args, "reference", ""),
            }),
            "stock_lots" => Ok(Self::Lots {
                sku: args
                    .get("sku")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string),
            }),
            "stock_expiring_lots" => Ok(Self::ExpiringLots {
                within_days: args
                    .get("within_days")
                    .and_then(Value::as_i64)
                    .unwrap_or(30),
            }),
            "stock_writedown" => Ok(Self::Writedown {
                sku: req_str(args, "sku")?,
                new_cost_cents: req_i64(args, "new_cost_cents")?,
                reason: opt_str(args, "reason", "Niederstwertprinzip"),
            }),
            "stock_reorder_plan" => Ok(Self::ReorderPlan {
                emit_bus: args
                    .get("emit_bus")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }),
            "stock_forecast" => Ok(Self::Forecast {
                sku: opt_text(args, "sku"),
            }),
            "stock_item_planning" => Ok(Self::ItemPlanning {
                sku: req_str(args, "sku")?,
                lead_time_days: args.get("lead_time_days").and_then(Value::as_i64),
                pack_size: args.get("pack_size").and_then(Value::as_i64),
                supplier: opt_text(args, "supplier"),
                cover_days: args.get("cover_days").and_then(Value::as_i64),
                safety_days: args.get("safety_days").and_then(Value::as_i64),
                purpose: opt_text(args, "purpose"),
                group: opt_text(args, "group"),
            }),
            "stock_calendar" => Ok(Self::Calendar {
                country: opt_str(args, "country", "AT"),
                year: args
                    .get("year")
                    .and_then(Value::as_i64)
                    .and_then(|y| i32::try_from(y).ok()),
            }),
            "stock_scan" => Ok(Self::Scan {
                code: req_str(args, "code")?,
                action: opt_str(args, "action", "lookup"),
                qty: args.get("qty").and_then(Value::as_i64).unwrap_or(1),
                unit_cost_cents: args.get("unit_cost_cents").and_then(Value::as_i64),
                reference: opt_str(args, "reference", "SCAN"),
            }),
            other => Err(StockError::Invalid(format!("unknown tool '{other}'"))),
        }
    }
}

pub fn dispatch(ctx: &Ctx<'_>, cmd: Command) -> Result<Value> {
    match cmd {
        Command::Status => {
            let items = ctx.store.list_items()?;
            let low = ctx.store.low_alerts()?;
            let val_cents = ctx.store.total_valuation_cents()?;
            Ok(json!({
                "app": APP,
                "version": VERSION,
                "items_count": items.len(),
                "low_stock_count": low.len(),
                "total_valuation_cents": val_cents,
                "active_inventur_id": ctx.store.active_inventur_id()?,
            }))
        }
        Command::SeedDemo => {
            let count = ctx.store.seed_demo()?;
            Ok(json!({ "seeded_items": count }))
        }
        Command::ListItems => Ok(json!({ "items": ctx.store.list_items()? })),
        Command::ItemUpsert {
            sku,
            name,
            ean,
            unit,
            location,
            min_stock,
            ekr_account,
        } => {
            let item = ctx.store.upsert_item(
                &sku,
                &name,
                &ean,
                &unit,
                &location,
                min_stock,
                &ekr_account,
            )?;
            Ok(json!({ "item": item }))
        }
        Command::Receive {
            sku,
            qty,
            unit_cost_cents,
            reference,
        } => {
            let mv = ctx.store.receive(&sku, qty, unit_cost_cents, &reference)?;
            Ok(json!({ "movement": mv }))
        }
        Command::Issue {
            sku,
            qty,
            reference,
        } => {
            let mv = ctx.store.issue(&sku, qty, &reference)?;
            let item = ctx.store.get_item(&sku)?;
            if let Some(bus) = ctx.bus {
                if item.min_stock > 0 && item.qty_on_hand <= item.min_stock {
                    let _ = bus.emit(
                        APP,
                        "taskcraft",
                        "stock.low",
                        json!({ "sku": item.sku, "qty": item.qty_on_hand, "min_stock": item.min_stock }),
                    );
                }
                let _ = bus.emit(
                    APP,
                    "buchcraft",
                    "stock.cogs_booked",
                    json!({ "sku": item.sku, "qty": qty, "cents": qty * mv.unit_cost_cents, "ekr": "5000" }),
                );
            }
            Ok(json!({ "movement": mv, "item": item }))
        }
        Command::Transfer {
            sku,
            to_location,
            reference,
        } => {
            let mv = ctx.store.transfer(&sku, &to_location, &reference)?;
            Ok(json!({ "movement": mv }))
        }
        Command::Storno {
            movement_id,
            reason,
        } => {
            let mv = ctx.store.storno(movement_id, &reason)?;
            Ok(json!({ "movement": mv }))
        }
        Command::Movements { limit } => {
            Ok(json!({ "movements": ctx.store.list_movements(limit)? }))
        }
        Command::LowAlerts => Ok(json!({ "low_stock": ctx.store.low_alerts()? })),
        Command::Valuation => Ok(json!({
            "total_valuation_cents": ctx.store.total_valuation_cents()?,
            "items": ctx.store.list_items()?,
        })),
        Command::InventurStart { note } => {
            let id = ctx.store.inventur_start(&note)?;
            Ok(json!({ "stocktake_id": id }))
        }
        Command::InventurCount {
            stocktake_id,
            sku,
            counted_qty,
        } => {
            ctx.store.inventur_count(stocktake_id, &sku, counted_qty)?;
            Ok(
                json!({ "ok": true, "stocktake_id": stocktake_id, "sku": sku, "counted_qty": counted_qty }),
            )
        }
        Command::InventurCommit { stocktake_id } => {
            let (adjusted, variance_cents) = ctx.store.inventur_commit(stocktake_id)?;
            if let Some(bus) = ctx.bus {
                let _ = bus.emit(
                    APP,
                    "buchcraft",
                    "stock.inventory_adjusted",
                    json!({ "stocktake_id": stocktake_id, "adjusted_skus": adjusted, "variance_cents": variance_cents }),
                );
            }
            Ok(
                json!({ "stocktake_id": stocktake_id, "adjusted_skus": adjusted, "variance_cents": variance_cents }),
            )
        }
        Command::PickCreate {
            source,
            reference,
            lines,
        } => {
            let pl = ctx.store.create_pick_list(&source, &reference, &lines)?;
            Ok(json!({ "pick_list": pl, "lines": ctx.store.get_pick_lines(pl.id)? }))
        }
        Command::PickList => Ok(json!({ "pick_lists": ctx.store.list_pick_lists()? })),
        Command::PickCommit { pick_list_id } => {
            let pl = ctx.store.commit_pick_list(pick_list_id)?;
            let lines = ctx.store.get_pick_lines(pick_list_id)?;
            if let Some(bus) = ctx.bus {
                for line in &lines {
                    if let Ok(item) = ctx.store.get_item(&line.sku) {
                        if item.min_stock > 0 && item.qty_on_hand <= item.min_stock {
                            let _ = bus.emit(
                                APP,
                                "taskcraft",
                                "stock.low",
                                json!({ "sku": item.sku, "qty": item.qty_on_hand, "min_stock": item.min_stock }),
                            );
                        }
                        let _ = bus.emit(
                            APP,
                            "buchcraft",
                            "stock.cogs_booked",
                            json!({ "sku": item.sku, "qty": line.qty, "cents": line.qty * item.unit_cost_cents, "ekr": "5000" }),
                        );
                    }
                }
            }
            Ok(json!({ "pick_list": pl, "lines": lines }))
        }
        Command::ExportCsv => Ok(json!({ "csv": ctx.store.export_csv()? })),
        Command::ImportCsv { csv } => {
            let imported = ctx.store.import_csv(&csv)?;
            Ok(json!({ "imported_items": imported }))
        }
        Command::InboxDrain => inbox_drain(ctx),
        Command::LotReceive {
            sku,
            qty,
            unit_cost_cents,
            lot_no,
            expires_at,
            reference,
        } => {
            let (mv, lot) = ctx.store.receive_lot(
                &sku,
                qty,
                unit_cost_cents,
                &lot_no,
                &expires_at,
                &reference,
            )?;
            Ok(json!({ "movement": mv, "lot": lot }))
        }
        Command::Lots { sku } => Ok(json!({ "lots": ctx.store.list_lots(sku.as_deref())? })),
        Command::ExpiringLots { within_days } => Ok(
            json!({ "expiring_lots": ctx.store.expiring_lots(within_days)?, "within_days": within_days }),
        ),
        Command::Writedown {
            sku,
            new_cost_cents,
            reason,
        } => {
            let item_before = ctx.store.get_item(&sku)?;
            let mv = ctx.store.writedown(&sku, new_cost_cents, &reason)?;
            let variance_cents =
                item_before.qty_on_hand * (new_cost_cents - item_before.unit_cost_cents);
            if let Some(bus) = ctx.bus {
                let _ = bus.emit(
                    APP,
                    "buchcraft",
                    "stock.inventory_adjusted",
                    json!({
                        "sku": sku,
                        "kind": "writedown",
                        "variance_cents": variance_cents,
                        "reason": reason,
                    }),
                );
            }
            Ok(json!({ "movement": mv, "variance_cents": variance_cents }))
        }
        Command::ReorderPlan { emit_bus } => {
            let plan = ctx.store.reorder_plan()?;
            if emit_bus {
                if let Some(bus) = ctx.bus {
                    for row in &plan {
                        let _ = bus.emit(
                            APP,
                            "taskcraft",
                            "stock.reorder_requested",
                            json!({
                                "sku": row.sku,
                                "suggested_qty": row.suggested_qty,
                                "estimated_cost_cents": row.estimated_cost_cents,
                            }),
                        );
                    }
                }
            }
            let total_estimated_cents: i64 = plan.iter().map(|r| r.estimated_cost_cents).sum();
            Ok(json!({
                "reorder_items": plan,
                "total_estimated_cents": total_estimated_cents,
            }))
        }
        Command::Forecast { sku } => {
            let today = chrono::Utc::now().date_naive();
            let lines = ctx.store.forecast(today, sku.as_deref())?;
            let due = lines
                .iter()
                .filter(|l| matches!(l.status.as_str(), "out" | "order_now" | "order_soon"))
                .count();
            Ok(json!({
                "as_of": today.to_string(),
                "to_order": due,
                "items": lines,
                "basis": "Units sold per day in stock over the last 28 days (90 when the item was in stock on fewer than 7 of them). Season and campaigns are not yet considered.",
            }))
        }
        Command::ItemPlanning {
            sku,
            lead_time_days,
            pack_size,
            supplier,
            cover_days,
            safety_days,
            purpose,
            group,
        } => {
            let mut p = ctx.store.planning(&sku)?;
            let before = p.clone();
            p.lead_time_days = lead_time_days.unwrap_or(p.lead_time_days);
            p.pack_size = pack_size.unwrap_or(p.pack_size);
            p.supplier = supplier.unwrap_or(p.supplier);
            p.cover_days = cover_days.unwrap_or(p.cover_days);
            p.safety_days = safety_days.unwrap_or(p.safety_days);
            p.purpose = purpose.unwrap_or(p.purpose);
            p.group = group.unwrap_or(p.group);
            let changed = p != before;
            let planning = if changed {
                ctx.store.set_planning(&p)?
            } else {
                p
            };
            Ok(json!({ "planning": planning, "changed": changed }))
        }
        Command::Calendar { country, year } => {
            use chrono::Datelike;
            let year = year.unwrap_or_else(|| chrono::Utc::now().year());
            Ok(json!({
                "country": country.trim().to_ascii_uppercase(),
                "year": year,
                "days": crate::calendar(&country, year)?,
                "note": "Nationwide public holidays and shopping seasons. Holidays of single federal states and school holidays are not included.",
            }))
        }
        Command::Scan {
            code,
            action,
            qty,
            unit_cost_cents,
            reference,
        } => {
            let item = ctx.store.find_by_code(&code)?;
            match action.trim().to_ascii_lowercase().as_str() {
                "lookup" => Ok(json!({ "item": item })),
                "receive" => {
                    let cost = unit_cost_cents.unwrap_or(item.unit_cost_cents);
                    let mv = ctx.store.receive(&item.sku, qty, cost, &reference)?;
                    let updated = ctx.store.get_item(&item.sku)?;
                    Ok(json!({ "movement": mv, "item": updated }))
                }
                "issue" => dispatch(
                    ctx,
                    Command::Issue {
                        sku: item.sku,
                        qty,
                        reference,
                    },
                ),
                other => Err(StockError::Invalid(format!(
                    "scan action '{other}' must be lookup, receive, or issue"
                ))),
            }
        }
    }
}
