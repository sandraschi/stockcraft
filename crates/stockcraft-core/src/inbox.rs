//! Events from the craft bus: pick lists, shop sales and returns.

use crate::command::Ctx;
use crate::{PickLineInput, Result, StockError, Store, APP};
use craft_biz::bus::Event;
use serde_json::{json, Value};

fn parse_bus_lines(payload: &Value) -> std::result::Result<Vec<PickLineInput>, String> {
    let arr = payload
        .get("lines")
        .or_else(|| payload.get("items"))
        .and_then(Value::as_array)
        .ok_or_else(|| "event payload missing 'lines' or 'items' array".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for row in arr {
        let sku = row
            .get("sku")
            .and_then(Value::as_str)
            .ok_or_else(|| "line missing 'sku'".to_string())?;
        let qty = row
            .get("qty")
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("line for {sku} missing integer 'qty'"))?;
        if qty <= 0 {
            return Err(format!("line for {sku} must have qty > 0"));
        }
        out.push(PickLineInput {
            sku: sku.to_string(),
            qty,
        });
    }
    if out.is_empty() {
        return Err("event has zero pick lines".into());
    }
    Ok(out)
}

pub fn inbox_drain(ctx: &Ctx<'_>) -> Result<Value> {
    let Some(bus) = ctx.bus else {
        return Ok(json!({ "drained": 0, "rejected": 0, "pick_lists": [] }));
    };
    let pending = bus
        .pending(APP)
        .map_err(|e| StockError::Invalid(format!("bus pending: {e}")))?;
    let mut drained = 0usize;
    let mut rejected = 0usize;
    let mut created = Vec::new();
    let mut moves = 0usize;
    for ev in pending {
        match ev.kind.as_str() {
            "channel.sale_committed" | "channel.return_restocked" => {
                match apply_channel_event(ctx.store, &ev) {
                    Ok(n) => {
                        let _ = bus.ack(APP, &ev.id);
                        drained += 1;
                        moves += n;
                    }
                    Err(reason) => {
                        let _ = bus.reject(APP, &ev.id, &reason);
                        rejected += 1;
                    }
                }
            }
            // Reservations are informational: stock moves when the sale commits.
            "channel.stock_reserved" => {
                let _ = bus.ack(APP, &ev.id);
                drained += 1;
            }
            "invoice.issued" | "bom.exported" => match parse_bus_lines(&ev.payload) {
                Ok(lines) => {
                    let reference = ev
                        .payload
                        .get("reference")
                        .or_else(|| ev.payload.get("invoice_no"))
                        .or_else(|| ev.payload.get("bom_id"))
                        .and_then(Value::as_str)
                        .unwrap_or(&ev.id);
                    match ctx.store.create_pick_list(&ev.source, reference, &lines) {
                        Ok(pl) => {
                            let _ = bus.ack(APP, &ev.id);
                            drained += 1;
                            created.push(pl);
                        }
                        Err(e) => {
                            let _ = bus.reject(APP, &ev.id, &e.to_string());
                            rejected += 1;
                        }
                    }
                }
                Err(reason) => {
                    let _ = bus.reject(APP, &ev.id, &reason);
                    rejected += 1;
                }
            },
            other => {
                let _ = bus.reject(APP, &ev.id, &format!("unsupported event kind '{other}'"));
                rejected += 1;
            }
        }
    }
    Ok(json!({
        "drained": drained,
        "rejected": rejected,
        "pick_lists": created,
        "stock_moves": moves,
    }))
}

/// Lines of a shop sale or return: a `lines` or `items` array, or one `sku`
/// and `qty` (Amazon). A subscription's `plan_sku` counts only when it is a
/// stocked item; most plans are services and move nothing.
fn channel_lines(store: &Store, p: &Value) -> std::result::Result<Vec<PickLineInput>, String> {
    if p.get("lines").or_else(|| p.get("items")).is_some() {
        return parse_bus_lines(p);
    }
    if let Some(sku) = p.get("sku").and_then(Value::as_str) {
        let qty = p
            .get("qty")
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("sale of {sku} missing integer 'qty'"))?;
        if qty <= 0 {
            return Err(format!("sale of {sku} must have qty > 0"));
        }
        return Ok(vec![PickLineInput {
            sku: sku.to_string(),
            qty,
        }]);
    }
    if let Some(plan) = p.get("plan_sku").and_then(Value::as_str) {
        if store.get_item(plan).is_ok() {
            return Ok(vec![PickLineInput {
                sku: plan.to_string(),
                qty: 1,
            }]);
        }
        return Ok(Vec::new());
    }
    Err("event payload lists no 'lines', 'items' or 'sku'".into())
}

/// "webshopcraft W-1001": the movement reference of a shop event.
fn channel_reference(ev: &Event) -> String {
    let own = [
        "receipt_no",
        "order_no",
        "order_number",
        "amazon_order_id",
        "sub_number",
    ]
    .iter()
    .find_map(|k| ev.payload.get(*k).and_then(Value::as_str))
    .unwrap_or(&ev.id);
    format!("{} {own}", ev.source)
}

/// Applies `channel.sale_committed` (goods out) or `channel.return_restocked`
/// (goods back in at the current average cost). Every line is checked first,
/// so an unknown SKU or a shortfall moves nothing and the event is rejected
/// with the counts; fix the stock and retry it. Returns the movements made.
pub(crate) fn apply_channel_event(store: &Store, ev: &Event) -> std::result::Result<usize, String> {
    // One write for the whole event: a failure on a later line leaves no
    // earlier line of it in the stock.
    store.write_with(|| apply_channel_lines(store, ev), |e| e.to_string())
}

fn apply_channel_lines(store: &Store, ev: &Event) -> std::result::Result<usize, String> {
    let lines = channel_lines(store, &ev.payload)?;
    let reference = channel_reference(ev);
    let mut need: std::collections::BTreeMap<&str, i64> = std::collections::BTreeMap::new();
    for l in &lines {
        *need.entry(l.sku.as_str()).or_default() += l.qty;
    }
    let sale = ev.kind == "channel.sale_committed";
    let mut cost = std::collections::BTreeMap::new();
    for (sku, qty) in &need {
        let item = store
            .get_item(sku)
            .map_err(|e| format!("{} for unknown SKU {sku}: {e}", ev.kind))?;
        if sale && item.qty_on_hand < *qty {
            return Err(format!(
                "insufficient stock for {sku}: have {}, sold {qty}; correct the count and retry",
                item.qty_on_hand
            ));
        }
        cost.insert(*sku, item.unit_cost_cents);
    }
    for l in &lines {
        let moved = if sale {
            store.issue(&l.sku, l.qty, &reference)
        } else {
            let unit = cost.get(l.sku.as_str()).copied().unwrap_or_default();
            store.receive(&l.sku, l.qty, unit, &reference)
        };
        moved.map_err(|e| e.to_string())?;
    }
    Ok(lines.len())
}
