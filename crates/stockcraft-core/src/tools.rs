//! MCP tool definitions.

use craft_biz::mcp::tool;
use serde_json::{json, Value};

pub fn tools() -> Vec<Value> {
    vec![
        tool(
            "stock_status",
            "Inventory counts, valuation in cents, and low-stock count.",
            json!({}),
            &[],
        ),
        tool(
            "stock_seed",
            "Seed demo inventory items if database is empty.",
            json!({}),
            &[],
        ),
        tool(
            "stock_list",
            "List all SKUs with quantities, bins, and moving-average cost.",
            json!({}),
            &[],
        ),
        tool(
            "stock_item_upsert",
            "Create or update an inventory SKU.",
            json!({
                "sku": { "type": "string" },
                "name": { "type": "string" },
                "ean": { "type": "string" },
                "unit": { "type": "string" },
                "location": { "type": "string" },
                "min_stock": { "type": "integer" },
                "ekr_account": { "type": "string" }
            }),
            &["sku", "name"],
        ),
        tool(
            "stock_receive",
            "Wareneingang: receive stock and update moving-average unit cost.",
            json!({
                "sku": { "type": "string" },
                "qty": { "type": "integer" },
                "unit_cost_cents": { "type": "integer" },
                "reference": { "type": "string" }
            }),
            &["sku", "qty", "unit_cost_cents"],
        ),
        tool(
            "stock_issue",
            "Warenausgang: issue stock at current moving-average cost and emit bus events.",
            json!({
                "sku": { "type": "string" },
                "qty": { "type": "integer" },
                "reference": { "type": "string" }
            }),
            &["sku", "qty"],
        ),
        tool(
            "stock_transfer",
            "Umlagerung: move an item to a new bin location.",
            json!({
                "sku": { "type": "string" },
                "to_location": { "type": "string" },
                "reference": { "type": "string" }
            }),
            &["sku", "to_location"],
        ),
        tool(
            "stock_storno",
            "Reverse a movement with a linked Storno entry.",
            json!({
                "movement_id": { "type": "integer" },
                "reason": { "type": "string" }
            }),
            &["movement_id"],
        ),
        tool(
            "stock_movements",
            "List recent immutable stock movements.",
            json!({ "limit": { "type": "integer" } }),
            &[],
        ),
        tool(
            "stock_low_alerts",
            "List items at or below Meldebestand (min_stock).",
            json!({}),
            &[],
        ),
        tool(
            "stock_valuation",
            "Total stock valuation in integer cents.",
            json!({}),
            &[],
        ),
        tool(
            "stock_inventur_start",
            "Start a new Inventur (stocktake) session.",
            json!({ "note": { "type": "string" } }),
            &[],
        ),
        tool(
            "stock_inventur_count",
            "Record counted quantity for a SKU in an active stocktake.",
            json!({
                "stocktake_id": { "type": "integer" },
                "sku": { "type": "string" },
                "counted_qty": { "type": "integer" }
            }),
            &["stocktake_id", "sku", "counted_qty"],
        ),
        tool(
            "stock_inventur_commit",
            "Commit an Inventur session and post variance movements.",
            json!({ "stocktake_id": { "type": "integer" } }),
            &["stocktake_id"],
        ),
        tool(
            "stock_pick_create",
            "Create a pick list (Kommissionierung) for one or more SKUs.",
            json!({
                "source": { "type": "string" },
                "reference": { "type": "string" },
                "lines": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "sku": { "type": "string" },
                            "qty": { "type": "integer" }
                        },
                        "required": ["sku", "qty"]
                    }
                }
            }),
            &["reference", "lines"],
        ),
        tool(
            "stock_pick_list",
            "List open and committed pick lists.",
            json!({}),
            &[],
        ),
        tool(
            "stock_pick_commit",
            "Commit a pick list and issue all picked SKUs from stock.",
            json!({ "pick_list_id": { "type": "integer" } }),
            &["pick_list_id"],
        ),
        tool(
            "stock_export_csv",
            "Export current stock levels and valuation as CSV.",
            json!({}),
            &[],
        ),
        tool(
            "stock_import_csv",
            "Import SKUs (and optional initial stock) from CSV text.",
            json!({ "csv": { "type": "string" } }),
            &["csv"],
        ),
        tool(
            "stock_inbox_drain",
            "Drain pending craft-biz bus events (invoice.issued, bom.exported) into pick lists.",
            json!({}),
            &[],
        ),
        tool(
            "stock_lot_receive",
            "Receive stock into a tracked batch/lot with optional MHD expiry date (YYYY-MM-DD).",
            json!({
                "sku": { "type": "string" },
                "qty": { "type": "integer" },
                "unit_cost_cents": { "type": "integer" },
                "lot_no": { "type": "string" },
                "expires_at": { "type": "string" },
                "reference": { "type": "string" }
            }),
            &["sku", "qty", "unit_cost_cents", "lot_no"],
        ),
        tool(
            "stock_lots",
            "List tracked batches/lots in FEFO order (optional SKU filter).",
            json!({ "sku": { "type": "string" } }),
            &[],
        ),
        tool(
            "stock_expiring_lots",
            "List active lots expiring within N days (MHD alert).",
            json!({ "within_days": { "type": "integer" } }),
            &[],
        ),
        tool(
            "stock_writedown",
            "Niederstwertprinzip: write down unit cost to a lower market value and emit adjustment.",
            json!({
                "sku": { "type": "string" },
                "new_cost_cents": { "type": "integer" },
                "reason": { "type": "string" }
            }),
            &["sku", "new_cost_cents"],
        ),
        tool(
            "stock_reorder_plan",
            "Generate reorder suggestions for all SKUs at or below Meldebestand.",
            json!({ "emit_bus": { "type": "boolean" } }),
            &[],
        ),
        tool(
            "stock_forecast",
            "Days of cover per item from the sales history: daily rate, the day the stock runs out, the day to order by and a proposed quantity. Most urgent first. Status is out, order_now, order_soon, fine, no_sales or too_new (in stock on fewer than 7 days: no rate yet, nothing proposed). Season and campaigns are not yet considered.",
            json!({ "sku": { "type": "string", "description": "One item; all items when left out." } }),
            &[],
        ),
        tool(
            "stock_item_planning",
            "Read an item's reorder settings (lead time, pack size, supplier, days one order should cover, safety days, purpose, group). Fields that are given are changed first.",
            json!({
                "sku": { "type": "string" },
                "lead_time_days": { "type": "integer" },
                "pack_size": { "type": "integer" },
                "supplier": { "type": "string" },
                "cover_days": { "type": "integer" },
                "safety_days": { "type": "integer" },
                "purpose": { "type": "string", "enum": ["sale", "part", "consumable"] },
                "group": { "type": "string" }
            }),
            &["sku"],
        ),
        tool(
            "stock_calendar",
            "Nationwide public holidays and shopping seasons (Easter, Mother's Day, Advent, Christmas) of Austria or Germany for a year. School holidays are not included.",
            json!({
                "country": { "type": "string", "enum": ["AT", "DE"] },
                "year": { "type": "integer" }
            }),
            &[],
        ),
        tool(
            "stock_scan",
            "USB-HID barcode/EAN or SKU scan: lookup, receive, or issue by code.",
            json!({
                "code": { "type": "string" },
                "action": { "type": "string", "enum": ["lookup", "receive", "issue"] },
                "qty": { "type": "integer" },
                "unit_cost_cents": { "type": "integer" },
                "reference": { "type": "string" }
            }),
            &["code"],
        ),
    ]
}
