//! Stocktake, pick lists, lots, write-down, reorder plan and CSV.

use crate::{
    InventurLine, Lot, Movement, PickLine, PickLineInput, PickList, ReorderItem, Result,
    StockError, Store,
};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};

impl Store {
    pub fn inventur_start(&self, note: &str) -> Result<i64> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO stocktakes (started_at, note) VALUES (?1, ?2)",
            params![now, note.trim()],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "INSERT INTO stocktake_lines (stocktake_id, sku, expected_qty, unit_cost_cents)
             SELECT ?1, sku, qty_on_hand, unit_cost_cents FROM items",
            params![id],
        )?;
        Ok(id)
    }

    pub fn inventur_count(&self, stocktake_id: i64, sku: &str, counted_qty: i64) -> Result<()> {
        if counted_qty < 0 {
            return Err(StockError::Invalid("counted_qty must be >= 0".into()));
        }
        let changed = self.conn.execute(
            "UPDATE stocktake_lines SET counted_qty = ?1 WHERE stocktake_id = ?2 AND sku = ?3",
            params![counted_qty, stocktake_id, sku.trim()],
        )?;
        if changed == 0 {
            return Err(StockError::NotFound(format!(
                "stocktake #{stocktake_id} sku '{sku}'"
            )));
        }
        Ok(())
    }

    pub fn inventur_lines(&self, stocktake_id: i64) -> Result<Vec<InventurLine>> {
        let mut stmt = self.conn.prepare(
            "SELECT l.sku, i.name, i.location, l.expected_qty, l.counted_qty, l.unit_cost_cents
             FROM stocktake_lines l
             JOIN items i ON i.sku = l.sku
             WHERE l.stocktake_id = ?1
             ORDER BY l.sku ASC",
        )?;
        let rows = stmt.query_map(params![stocktake_id], |r| {
            Ok(InventurLine {
                sku: r.get(0)?,
                name: r.get(1)?,
                location: r.get(2)?,
                expected_qty: r.get(3)?,
                counted_qty: r.get(4)?,
                unit_cost_cents: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn inventur_commit(&self, stocktake_id: i64) -> Result<(i64, i64)> {
        self.write(|| self.inventur_commit_in_write(stocktake_id))
    }

    fn inventur_commit_in_write(&self, stocktake_id: i64) -> Result<(i64, i64)> {
        let committed: Option<String> = self
            .conn
            .query_row(
                "SELECT committed_at FROM stocktakes WHERE id = ?1",
                params![stocktake_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| StockError::NotFound(format!("stocktake #{stocktake_id}")))?;
        if committed.is_some() {
            return Err(StockError::Invalid(format!(
                "stocktake #{stocktake_id} already committed"
            )));
        }

        let lines = self.inventur_lines(stocktake_id)?;
        let now = Utc::now().to_rfc3339();
        let mut adjusted = 0_i64;
        let mut variance_cents = 0_i64;

        for l in lines {
            let Some(counted) = l.counted_qty else {
                continue;
            };
            let delta = counted - l.expected_qty;
            if delta == 0 {
                continue;
            }
            adjusted += 1;
            variance_cents += delta * l.unit_cost_cents;
            self.conn.execute(
                "UPDATE items SET qty_on_hand = ?1 WHERE sku = ?2",
                params![counted, l.sku],
            )?;
            self.conn.execute(
                "INSERT INTO movements (created_at, sku, kind, qty_delta, unit_cost_cents, location, reference)
                 VALUES (?1, ?2, 'InventurDiff', ?3, ?4, ?5, ?6)",
                params![now, l.sku, delta, l.unit_cost_cents, l.location, format!("Inventur #{stocktake_id}")],
            )?;
        }

        self.conn.execute(
            "UPDATE stocktakes SET committed_at = ?1 WHERE id = ?2",
            params![now, stocktake_id],
        )?;
        Ok((adjusted, variance_cents))
    }

    pub fn active_inventur_id(&self) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM stocktakes WHERE committed_at IS NULL ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn seed_demo(&self) -> Result<usize> {
        if !self.list_items()?.is_empty() {
            return Ok(0);
        }
        self.upsert_item(
            "RAM-DDR5-32",
            "DDR5-5600 32GB ECC Module",
            "9001234000011",
            "pcs",
            "A-01-01",
            8,
            "1600",
        )?;
        self.upsert_item(
            "NVME-2TB-PRO",
            "NVMe PCIe 4.0 2TB SSD",
            "9001234000028",
            "pcs",
            "A-01-02",
            6,
            "1600",
        )?;
        self.upsert_item(
            "PSU-1000W",
            "1000W 80+ Platinum PSU",
            "9001234000035",
            "pcs",
            "B-02-01",
            4,
            "1600",
        )?;
        self.upsert_item(
            "CAT6A-3M",
            "Cat6A Patch Cable 3m",
            "9001234000042",
            "pcs",
            "C-01-04",
            20,
            "1600",
        )?;

        self.receive("RAM-DDR5-32", 14, 11_500, "PO-2026-101")?;
        self.receive("NVME-2TB-PRO", 5, 13_900, "PO-2026-102")?;
        self.receive("PSU-1000W", 6, 16_500, "PO-2026-103")?;
        self.receive("CAT6A-3M", 18, 650, "PO-2026-104")?;
        self.issue("RAM-DDR5-32", 4, "BUILD-WS-04")?;
        Ok(4)
    }

    pub fn create_pick_list(
        &self,
        source: &str,
        reference: &str,
        lines: &[PickLineInput],
    ) -> Result<PickList> {
        if lines.is_empty() {
            return Err(StockError::Invalid(
                "pick list requires at least one line".into(),
            ));
        }
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO pick_lists (source, reference, status, created_at) VALUES (?1, ?2, 'open', ?3)",
            params![source, reference, now],
        )?;
        let id = self.conn.last_insert_rowid();
        for line in lines {
            if line.qty <= 0 {
                return Err(StockError::Invalid(format!(
                    "pick qty for {} must be > 0",
                    line.sku
                )));
            }
            self.conn.execute(
                "INSERT INTO pick_list_lines (pick_list_id, sku, qty) VALUES (?1, ?2, ?3)
                 ON CONFLICT(pick_list_id, sku) DO UPDATE SET qty = qty + excluded.qty",
                params![id, line.sku, line.qty],
            )?;
        }
        self.get_pick_list(id)
    }

    pub fn get_pick_list(&self, id: i64) -> Result<PickList> {
        self.conn
            .query_row(
                "SELECT p.id, p.source, p.reference, p.status, p.created_at, p.committed_at,
                        (SELECT COUNT(*) FROM pick_list_lines l WHERE l.pick_list_id = p.id)
                 FROM pick_lists p WHERE p.id = ?1",
                params![id],
                |r| {
                    Ok(PickList {
                        id: r.get(0)?,
                        source: r.get(1)?,
                        reference: r.get(2)?,
                        status: r.get(3)?,
                        created_at: r.get(4)?,
                        committed_at: r.get(5)?,
                        line_count: r.get(6)?,
                    })
                },
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => {
                    StockError::Invalid(format!("pick list {id} not found"))
                }
                other => StockError::Sql(other),
            })
    }

    pub fn list_pick_lists(&self) -> Result<Vec<PickList>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.source, p.reference, p.status, p.created_at, p.committed_at,
                    (SELECT COUNT(*) FROM pick_list_lines l WHERE l.pick_list_id = p.id)
             FROM pick_lists p ORDER BY p.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PickList {
                id: r.get(0)?,
                source: r.get(1)?,
                reference: r.get(2)?,
                status: r.get(3)?,
                created_at: r.get(4)?,
                committed_at: r.get(5)?,
                line_count: r.get(6)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn get_pick_lines(&self, pick_list_id: i64) -> Result<Vec<PickLine>> {
        let mut stmt = self.conn.prepare(
            "SELECT l.pick_list_id, l.sku, l.qty, COALESCE(i.location, ''), COALESCE(i.qty_on_hand, 0)
             FROM pick_list_lines l
             LEFT JOIN items i ON i.sku = l.sku
             WHERE l.pick_list_id = ?1
             ORDER BY l.sku",
        )?;
        let rows = stmt.query_map(params![pick_list_id], |r| {
            Ok(PickLine {
                pick_list_id: r.get(0)?,
                sku: r.get(1)?,
                qty: r.get(2)?,
                location: r.get(3)?,
                qty_on_hand: r.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn commit_pick_list(&self, pick_list_id: i64) -> Result<PickList> {
        self.write(|| self.commit_pick_list_in_write(pick_list_id))
    }

    fn commit_pick_list_in_write(&self, pick_list_id: i64) -> Result<PickList> {
        let pl = self.get_pick_list(pick_list_id)?;
        if pl.status != "open" {
            return Err(StockError::Invalid(format!(
                "pick list {pick_list_id} is already {}",
                pl.status
            )));
        }
        let lines = self.get_pick_lines(pick_list_id)?;
        for line in &lines {
            let item = self.get_item(&line.sku)?;
            if item.qty_on_hand < line.qty {
                return Err(StockError::InsufficientStock {
                    sku: line.sku.clone(),
                    have: item.qty_on_hand,
                    need: line.qty,
                });
            }
        }
        let reference = format!("PICK-{pick_list_id}:{}", pl.reference);
        for line in &lines {
            self.issue(&line.sku, line.qty, &reference)?;
        }
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "UPDATE pick_lists SET status = 'committed', committed_at = ?1 WHERE id = ?2",
            params![now, pick_list_id],
        )?;
        self.get_pick_list(pick_list_id)
    }

    pub fn export_csv(&self) -> Result<String> {
        let items = self.list_items()?;
        let mut out = String::from("sku,name,ean,unit,location,qty_on_hand,min_stock,unit_cost_cents,valuation_cents,ekr_account\n");
        for it in items {
            let val = it.qty_on_hand * it.unit_cost_cents;
            let name = it.name.replace('"', "\"\"");
            out.push_str(&format!(
                "{},\"{}\",{},{},{},{},{},{},{},{}\n",
                it.sku,
                name,
                it.ean,
                it.unit,
                it.location,
                it.qty_on_hand,
                it.min_stock,
                it.unit_cost_cents,
                val,
                it.ekr_account
            ));
        }
        Ok(out)
    }

    pub fn receive_lot(
        &self,
        sku: &str,
        qty: i64,
        unit_cost_cents: i64,
        lot_no: &str,
        expires_at: &str,
        reference: &str,
    ) -> Result<(Movement, Lot)> {
        self.write(|| {
            self.receive_lot_in_write(sku, qty, unit_cost_cents, lot_no, expires_at, reference)
        })
    }

    fn receive_lot_in_write(
        &self,
        sku: &str,
        qty: i64,
        unit_cost_cents: i64,
        lot_no: &str,
        expires_at: &str,
        reference: &str,
    ) -> Result<(Movement, Lot)> {
        let lot_trim = lot_no.trim();
        if lot_trim.is_empty() {
            return Err(StockError::Invalid("lot_no must not be empty".into()));
        }
        let ref_str = if reference.trim().is_empty() {
            format!("LOT:{lot_trim}")
        } else {
            format!("{reference} [LOT:{lot_trim}]")
        };
        let mv = self.receive(sku, qty, unit_cost_cents, &ref_str)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO lots (sku, lot_no, expires_at, qty_on_hand, unit_cost_cents, received_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(sku, lot_no) DO UPDATE SET
               qty_on_hand = qty_on_hand + excluded.qty_on_hand,
               expires_at = CASE WHEN excluded.expires_at != '' THEN excluded.expires_at ELSE lots.expires_at END,
               unit_cost_cents = excluded.unit_cost_cents",
            params![sku, lot_trim, expires_at.trim(), qty, unit_cost_cents, now],
        )?;
        let lot = self.conn.query_row(
            "SELECT id, sku, lot_no, expires_at, qty_on_hand, unit_cost_cents, received_at
             FROM lots WHERE sku = ?1 AND lot_no = ?2",
            params![sku, lot_trim],
            |r| {
                Ok(Lot {
                    id: r.get(0)?,
                    sku: r.get(1)?,
                    lot_no: r.get(2)?,
                    expires_at: r.get(3)?,
                    qty_on_hand: r.get(4)?,
                    unit_cost_cents: r.get(5)?,
                    received_at: r.get(6)?,
                })
            },
        )?;
        Ok((mv, lot))
    }

    pub fn list_lots(&self, sku_filter: Option<&str>) -> Result<Vec<Lot>> {
        let mut out = Vec::new();
        if let Some(sku) = sku_filter.filter(|s| !s.trim().is_empty()) {
            let mut stmt = self.conn.prepare(
                "SELECT id, sku, lot_no, expires_at, qty_on_hand, unit_cost_cents, received_at
                 FROM lots WHERE sku = ?1
                 ORDER BY CASE WHEN expires_at = '' THEN 1 ELSE 0 END, expires_at ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![sku], |r| {
                Ok(Lot {
                    id: r.get(0)?,
                    sku: r.get(1)?,
                    lot_no: r.get(2)?,
                    expires_at: r.get(3)?,
                    qty_on_hand: r.get(4)?,
                    unit_cost_cents: r.get(5)?,
                    received_at: r.get(6)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, sku, lot_no, expires_at, qty_on_hand, unit_cost_cents, received_at
                 FROM lots
                 ORDER BY CASE WHEN expires_at = '' THEN 1 ELSE 0 END, expires_at ASC, id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(Lot {
                    id: r.get(0)?,
                    sku: r.get(1)?,
                    lot_no: r.get(2)?,
                    expires_at: r.get(3)?,
                    qty_on_hand: r.get(4)?,
                    unit_cost_cents: r.get(5)?,
                    received_at: r.get(6)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    pub fn expiring_lots(&self, within_days: i64) -> Result<Vec<Lot>> {
        let days = within_days.max(0);
        let cutoff = (Utc::now() + chrono::Duration::days(days))
            .format("%Y-%m-%d")
            .to_string();
        let mut stmt = self.conn.prepare(
            "SELECT id, sku, lot_no, expires_at, qty_on_hand, unit_cost_cents, received_at
             FROM lots
             WHERE qty_on_hand > 0 AND expires_at != '' AND expires_at <= ?1
             ORDER BY expires_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![cutoff], |r| {
            Ok(Lot {
                id: r.get(0)?,
                sku: r.get(1)?,
                lot_no: r.get(2)?,
                expires_at: r.get(3)?,
                qty_on_hand: r.get(4)?,
                unit_cost_cents: r.get(5)?,
                received_at: r.get(6)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn writedown(&self, sku: &str, new_cost_cents: i64, reason: &str) -> Result<Movement> {
        self.write(|| self.writedown_in_write(sku, new_cost_cents, reason))
    }

    fn writedown_in_write(&self, sku: &str, new_cost_cents: i64, reason: &str) -> Result<Movement> {
        if new_cost_cents < 0 {
            return Err(StockError::Invalid("new_cost_cents must be >= 0".into()));
        }
        let item = self.get_item(sku)?;
        if new_cost_cents >= item.unit_cost_cents {
            return Err(StockError::Invalid(format!(
                "Niederstwertprinzip: new cost ({new_cost_cents}) must be strictly less than current cost ({})",
                item.unit_cost_cents
            )));
        }
        let delta_per_unit = new_cost_cents - item.unit_cost_cents;
        let now = Utc::now().to_rfc3339();
        let ref_note = format!(
            "{} ({} -> {} ct)",
            if reason.trim().is_empty() {
                "Niederstwertprinzip"
            } else {
                reason.trim()
            },
            item.unit_cost_cents,
            new_cost_cents
        );
        self.conn.execute(
            "UPDATE items SET unit_cost_cents = ?1 WHERE sku = ?2",
            params![new_cost_cents, sku],
        )?;
        self.conn.execute(
            "INSERT INTO movements (created_at, sku, kind, qty_delta, unit_cost_cents, location, reference)
             VALUES (?1, ?2, 'writedown', 0, ?3, ?4, ?5)",
            params![now, sku, delta_per_unit, item.location, ref_note],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_movement(id)
    }

    pub fn reorder_plan(&self) -> Result<Vec<ReorderItem>> {
        let low = self.low_alerts()?;
        Ok(low
            .into_iter()
            .map(|it| {
                let target = (it.min_stock * 2).max(it.min_stock + 1);
                let suggested_qty = (target - it.qty_on_hand).max(1);
                let estimated_cost_cents = suggested_qty * it.unit_cost_cents;
                ReorderItem {
                    sku: it.sku,
                    name: it.name,
                    location: it.location,
                    qty_on_hand: it.qty_on_hand,
                    min_stock: it.min_stock,
                    suggested_qty,
                    unit_cost_cents: it.unit_cost_cents,
                    estimated_cost_cents,
                }
            })
            .collect())
    }

    pub fn import_csv(&self, csv_text: &str) -> Result<usize> {
        let mut lines = csv_text.lines().filter(|l| !l.trim().is_empty());
        let Some(header_line) = lines.next() else {
            return Err(StockError::Invalid("CSV is empty".into()));
        };
        let headers: Vec<String> = parse_csv_row(header_line)
            .into_iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .collect();
        let idx = |name: &str| headers.iter().position(|h| h == name);
        let sku_i =
            idx("sku").ok_or_else(|| StockError::Invalid("CSV missing 'sku' column".into()))?;
        let name_i =
            idx("name").ok_or_else(|| StockError::Invalid("CSV missing 'name' column".into()))?;
        let ean_i = idx("ean");
        let unit_i = idx("unit");
        let loc_i = idx("location");
        let min_i = idx("min_stock");
        let ekr_i = idx("ekr_account");
        let qty_i = idx("qty_on_hand");
        let cost_i = idx("unit_cost_cents");

        let mut count = 0usize;
        for row_str in lines {
            let cols = parse_csv_row(row_str);
            let get = |i: Option<usize>| -> String {
                i.and_then(|k| cols.get(k))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default()
            };
            let sku = get(Some(sku_i));
            let name = get(Some(name_i));
            if sku.is_empty() || name.is_empty() {
                continue;
            }
            let ean = get(ean_i);
            let unit = {
                let u = get(unit_i);
                if u.is_empty() {
                    "pcs".into()
                } else {
                    u
                }
            };
            let location = {
                let l = get(loc_i);
                if l.is_empty() {
                    "A-01-01".into()
                } else {
                    l
                }
            };
            let min_stock = get(min_i).parse::<i64>().unwrap_or(0);
            let ekr = {
                let e = get(ekr_i);
                if e.is_empty() {
                    "1600".into()
                } else {
                    e
                }
            };
            let item = self.upsert_item(&sku, &name, &ean, &unit, &location, min_stock, &ekr)?;
            let qty = get(qty_i).parse::<i64>().unwrap_or(0);
            let cost = get(cost_i).parse::<i64>().unwrap_or(0);
            if item.qty_on_hand == 0 && qty > 0 {
                self.receive(&sku, qty, cost, "CSV-IMPORT")?;
            }
            count += 1;
        }
        Ok(count)
    }
}

fn parse_csv_row(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    cur.push('"');
                    let _ = chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                out.push(cur.clone());
                cur.clear();
            }
            other => cur.push(other),
        }
    }
    out.push(cur);
    out
}
