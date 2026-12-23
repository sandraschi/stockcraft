//! Records of the inventory store.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub sku: String,
    pub name: String,
    pub ean: String,
    pub unit: String,
    pub location: String,
    pub min_stock: i64,
    pub qty_on_hand: i64,
    pub unit_cost_cents: i64,
    pub ekr_account: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Movement {
    pub id: i64,
    pub created_at: String,
    pub sku: String,
    pub kind: String,
    pub qty_delta: i64,
    pub unit_cost_cents: i64,
    pub location: String,
    pub reference: String,
    pub storno_of: Option<i64>,
    pub stornoed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InventurLine {
    pub sku: String,
    pub name: String,
    pub location: String,
    pub expected_qty: i64,
    pub counted_qty: Option<i64>,
    pub unit_cost_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickList {
    pub id: i64,
    pub source: String,
    pub reference: String,
    pub status: String,
    pub created_at: String,
    pub committed_at: Option<String>,
    pub line_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickLine {
    pub pick_list_id: i64,
    pub sku: String,
    pub qty: i64,
    pub location: String,
    pub qty_on_hand: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickLineInput {
    pub sku: String,
    pub qty: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lot {
    pub id: i64,
    pub sku: String,
    pub lot_no: String,
    pub expires_at: String,
    pub qty_on_hand: i64,
    pub unit_cost_cents: i64,
    pub received_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReorderItem {
    pub sku: String,
    pub name: String,
    pub location: String,
    pub qty_on_hand: i64,
    pub min_stock: i64,
    pub suggested_qty: i64,
    pub unit_cost_cents: i64,
    pub estimated_cost_cents: i64,
}
