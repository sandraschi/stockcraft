use crate::inbox::apply_channel_lines;
use crate::*;
use chrono::Utc;
use craft_biz::bus::{Bus, Event};
use serde_json::{json, Value};

#[test]
fn moving_average_and_issue_valuation() -> Result<()> {
    let store = Store::open_in_memory()?;
    store.upsert_item("SKU-1", "Bolt M6", "", "pcs", "A-01", 5, "1600")?;
    store.receive("SKU-1", 10, 100, "PO-1")?;
    store.receive("SKU-1", 10, 200, "PO-2")?;
    let item = store.get_item("SKU-1")?;
    assert_eq!(item.qty_on_hand, 20);
    assert_eq!(item.unit_cost_cents, 150);

    let mv = store.issue("SKU-1", 5, "ORD-1")?;
    assert_eq!(mv.qty_delta, -5);
    assert_eq!(mv.unit_cost_cents, 150);
    assert_eq!(store.total_valuation_cents()?, 15 * 150);
    Ok(())
}

/// Makes the ledger insert fail for references that contain "CRASH", the
/// way a full disk or a killed process would between the two statements.
fn break_ledger_for_crash_references(store: &Store) -> Result<()> {
    store.conn.execute_batch(
        "CREATE TEMP TRIGGER crash_between_statements BEFORE INSERT ON movements
             WHEN NEW.reference LIKE '%CRASH%'
             BEGIN SELECT RAISE(ABORT, 'simulated crash'); END;",
    )?;
    Ok(())
}

#[test]
fn a_write_that_fails_halfway_changes_nothing() -> Result<()> {
    let store = Store::open_in_memory()?;
    store.upsert_item("SKU-T", "Relay", "", "pcs", "A-01", 0, "1600")?;
    let first = store.receive("SKU-T", 10, 100, "PO-1")?;
    store.issue("SKU-T", 2, "ORD-1")?;
    break_ledger_for_crash_references(&store)?;
    let before = store.get_item("SKU-T")?;
    let ledger = store.list_movements(100)?.len();

    assert!(store.receive("SKU-T", 5, 300, "PO-CRASH").is_err());
    assert!(store.issue("SKU-T", 3, "ORD-CRASH").is_err());
    assert!(store.transfer("SKU-T", "Z-99", "CRASH").is_err());
    assert!(store.storno(first.id, "CRASH").is_err());
    assert!(store
        .receive_lot("SKU-T", 4, 100, "L1", "", "PO-CRASH")
        .is_err());

    let after = store.get_item("SKU-T")?;
    assert_eq!(after.qty_on_hand, before.qty_on_hand);
    assert_eq!(after.unit_cost_cents, before.unit_cost_cents);
    assert_eq!(after.location, before.location);
    assert_eq!(store.list_movements(100)?.len(), ledger);
    assert!(store.list_lots(Some("SKU-T"))?.is_empty());
    // The store is usable afterwards: no write was left open.
    store.receive("SKU-T", 1, 100, "PO-2")?;
    Ok(())
}

#[test]
fn a_shop_sale_that_fails_on_its_second_line_moves_no_line() -> Result<()> {
    let store = Store::open_in_memory()?;
    store.upsert_item("A", "First", "", "pcs", "A-01", 0, "1600")?;
    store.upsert_item("B", "Second", "", "pcs", "A-02", 0, "1600")?;
    store.receive("A", 5, 100, "PO-1")?;
    store.receive("B", 5, 100, "PO-1")?;
    store.conn.execute_batch(
        "CREATE TEMP TRIGGER fail_on_b BEFORE INSERT ON movements
             WHEN NEW.sku = 'B' AND NEW.kind = 'GoodsOut'
             BEGIN SELECT RAISE(ABORT, 'simulated crash'); END;",
    )?;
    let ev = Event {
        id: "ev-1".into(),
        version: craft_biz::bus::EVENT_VERSION,
        kind: "channel.sale_committed".into(),
        source: "webshopcraft".into(),
        payload: json!({ "order_no": "W-1", "lines": [
                { "sku": "A", "qty": 2 }, { "sku": "B", "qty": 2 } ] }),
        target: APP.into(),
        created: Utc::now().to_rfc3339(),
        error: None,
    };
    let applied = store.write_with(|| apply_channel_lines(&store, &ev), |e| e.to_string());
    assert!(applied.is_err());
    assert_eq!(store.get_item("A")?.qty_on_hand, 5);
    assert_eq!(store.get_item("B")?.qty_on_hand, 5);
    Ok(())
}

#[test]
fn reversing_a_receipt_restores_the_average_cost_and_valuation() -> Result<()> {
    let store = Store::open_in_memory()?;
    store.upsert_item("SKU-V", "Valve", "", "pcs", "A-01", 0, "1600")?;
    store.receive("SKU-V", 10, 100, "PO-1")?;
    let before = store.get_item("SKU-V")?;
    let value_before = store.total_valuation_cents()?;

    let dear = store.receive("SKU-V", 10, 300, "PO-2 wrong price")?;
    assert!(store.get_item("SKU-V")?.unit_cost_cents > before.unit_cost_cents);
    store.storno(dear.id, "wrong price")?;

    let after = store.get_item("SKU-V")?;
    assert_eq!(after.qty_on_hand, before.qty_on_hand);
    assert_eq!(after.unit_cost_cents, before.unit_cost_cents);
    assert_eq!(store.total_valuation_cents()?, value_before);
    Ok(())
}

#[test]
fn reversing_an_issue_puts_the_goods_back_at_their_issue_cost() -> Result<()> {
    let store = Store::open_in_memory()?;
    store.upsert_item("SKU-W", "Washer", "", "pcs", "A-01", 0, "1600")?;
    store.receive("SKU-W", 10, 100, "PO-1")?;
    let out = store.issue("SKU-W", 4, "ORD-1")?;
    store.receive("SKU-W", 6, 300, "PO-2")?;
    let value_before = store.total_valuation_cents()?;
    store.storno(out.id, "order cancelled")?;
    // Four units worth 100 each came back; the value grows by that and
    // by no more, apart from what whole-cent rounding takes.
    let grown = store.total_valuation_cents()? - value_before;
    assert!((400 - 16..=400).contains(&grown), "grew by {grown}");
    Ok(())
}

#[test]
fn two_programs_on_one_file_do_not_lose_each_others_movements() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "stockcraft-two-programs-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let path = dir.join("stock.db");
    let app = Store::open(&path)?;
    let agent = Store::open(&path)?;
    app.upsert_item("SKU-P", "Pump", "", "pcs", "A-01", 0, "1600")?;
    app.receive("SKU-P", 10, 100, "PO-1")?;
    // The agent's write is open while the app tries to issue.
    agent.conn.execute_batch("BEGIN IMMEDIATE")?;
    app.conn
        .busy_timeout(std::time::Duration::from_millis(50))?;
    assert!(app.issue("SKU-P", 3, "ORD-APP").is_err());
    agent.conn.execute_batch("ROLLBACK")?;
    agent.issue("SKU-P", 4, "ORD-AGENT")?;
    app.issue("SKU-P", 3, "ORD-APP")?;
    assert_eq!(agent.get_item("SKU-P")?.qty_on_hand, 3);
    Ok(())
}

#[test]
fn storno_reverses_movement_and_blocks_double_storno() -> Result<()> {
    let store = Store::open_in_memory()?;
    store.upsert_item("SKU-2", "Cable", "", "pcs", "B-01", 2, "1600")?;
    let mv = store.receive("SKU-2", 10, 500, "PO-1")?;
    let st = store.storno(mv.id, "wrong qty")?;
    assert_eq!(st.qty_delta, -10);
    assert_eq!(store.get_item("SKU-2")?.qty_on_hand, 0);
    assert!(store.storno(mv.id, "again").is_err());
    Ok(())
}

#[test]
fn insufficient_stock_is_rejected() -> Result<()> {
    let store = Store::open_in_memory()?;
    store.upsert_item("SKU-3", "Switch", "", "pcs", "C-01", 1, "1600")?;
    store.receive("SKU-3", 2, 1000, "PO-1")?;
    assert!(matches!(
        store.issue("SKU-3", 3, "ORD-1"),
        Err(StockError::InsufficientStock {
            have: 2,
            need: 3,
            ..
        })
    ));
    Ok(())
}

#[test]
fn low_alerts_and_inventur_commit() -> Result<()> {
    let store = Store::open_in_memory()?;
    store.upsert_item("SKU-4", "Sensor", "", "pcs", "D-01", 10, "1600")?;
    store.receive("SKU-4", 8, 2500, "PO-1")?;
    assert_eq!(store.low_alerts()?.len(), 1);

    let st_id = store.inventur_start("Year-end")?;
    store.inventur_count(st_id, "SKU-4", 6)?;
    let (adj, var_cents) = store.inventur_commit(st_id)?;
    assert_eq!(adj, 1);
    assert_eq!(var_cents, -5000);
    assert_eq!(store.get_item("SKU-4")?.qty_on_hand, 6);
    Ok(())
}

#[test]
fn command_dispatch_roundtrip() -> Result<()> {
    let store = Store::open_in_memory()?;
    let ctx = Ctx {
        store: &store,
        bus: None,
    };
    let seeded = dispatch(&ctx, Command::SeedDemo)?;
    assert_eq!(seeded["seeded_items"], 4);
    let status = dispatch(&ctx, Command::Status)?;
    assert_eq!(status["items_count"], 4);
    assert_eq!(status["low_stock_count"], 2);
    Ok(())
}

#[test]
fn pick_list_commit_and_csv_export() -> Result<()> {
    let store = Store::open_in_memory()?;
    store.upsert_item("SKU-P1", "Relay 24V", "", "pcs", "E-01", 2, "1600")?;
    store.receive("SKU-P1", 10, 400, "PO-10")?;
    let pl = store.create_pick_list(
        "manual",
        "ORD-99",
        &[PickLineInput {
            sku: "SKU-P1".into(),
            qty: 3,
        }],
    )?;
    assert_eq!(pl.status, "open");
    let committed = store.commit_pick_list(pl.id)?;
    assert_eq!(committed.status, "committed");
    assert_eq!(store.get_item("SKU-P1")?.qty_on_hand, 7);
    let csv = store.export_csv()?;
    assert!(csv.contains("SKU-P1,\"Relay 24V\""));
    Ok(())
}

#[test]
fn inbox_drain_consumes_bus_events() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "stockcraft-bus-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let bus = Bus::new(&dir);
    let _ = bus.emit(
        "billcraft",
        "stockcraft",
        "invoice.issued",
        json!({
            "invoice_no": "INV-2026-01",
            "lines": [{ "sku": "SKU-B1", "qty": 2 }]
        }),
    );
    let store = Store::open_in_memory()?;
    let ctx = Ctx {
        store: &store,
        bus: Some(&bus),
    };
    let out = dispatch(&ctx, Command::InboxDrain)?;
    assert_eq!(out["drained"], 1);
    assert_eq!(out["rejected"], 0);
    let lists = store.list_pick_lists()?;
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].reference, "INV-2026-01");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A sale whose acknowledgement was lost is still waiting in the inbox. It
/// must not leave the stock a second time.
#[test]
fn inbox_drain_applies_a_sale_only_once() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "stockcraft-once-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let store = Store::open_in_memory()?;
    store.upsert_item("MUG-01", "Mug", "", "pc", "A-01", 0, "1600")?;
    store.receive("MUG-01", 10, 400, "PO-1")?;
    let bus = Bus::new(&dir);
    let sale = json!({"order_no": "W-1", "items": [{"sku": "MUG-01", "qty": 2}]});
    let ev = bus
        .emit("webshopcraft", "stockcraft", "channel.sale_committed", sale)
        .map_err(|e| StockError::Invalid(e.to_string()))?;
    let ctx = Ctx {
        store: &store,
        bus: Some(&bus),
    };
    // The state after a lost acknowledgement: applied and recorded, still waiting.
    store.write(|| {
        store.issue("MUG-01", 2, "webshopcraft W-1")?;
        store.mark_bus_event_applied(&ev.id)
    })?;
    let out = dispatch(&ctx, Command::InboxDrain)?;
    assert_eq!(out["repeated"], 1);
    assert_eq!(out["drained"], 0);
    assert_eq!(store.get_item("MUG-01")?.qty_on_hand, 8);
    // A fresh sale is recorded by the drain itself, so it too is safe to see again.
    let second = json!({"order_no": "W-2", "items": [{"sku": "MUG-01", "qty": 1}]});
    let ev2 = bus
        .emit(
            "webshopcraft",
            "stockcraft",
            "channel.sale_committed",
            second,
        )
        .map_err(|e| StockError::Invalid(e.to_string()))?;
    let out = dispatch(&ctx, Command::InboxDrain)?;
    assert_eq!(out["drained"], 1);
    assert!(store.bus_event_applied(&ev2.id)?);
    assert_eq!(store.get_item("MUG-01")?.qty_on_hand, 7);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn inbox_drain_moves_stock_for_shop_sales_and_returns() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "stockcraft-shop-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let store = Store::open_in_memory()?;
    let csv = "sku,name,ean,unit,location,qty_on_hand,min_stock,unit_cost_cents,ekr_account\n\
                   MUG-01,Mug,4001,pc,A-01,10,2,400,1600\n\
                   TEE-01,Tee,4002,pc,A-02,1,2,900,1600\n";
    assert_eq!(store.import_csv(csv)?, 2);
    let bus = Bus::new(&dir);
    let emit = |source: &str, kind: &str, payload: Value| {
        let _ = bus.emit(source, "stockcraft", kind, payload);
    };
    emit(
        "webshopcraft",
        "channel.sale_committed",
        json!({"order_no": "W-1", "items": [{"sku": "MUG-01", "qty": 2}]}),
    );
    emit(
        "amazonshopcraft",
        "channel.sale_committed",
        json!({"amazon_order_id": "A-1", "sku": "MUG-01", "qty": 1}),
    );
    // Two mugs and two tees: the tee is short, so neither line moves.
    emit(
        "shopcraft",
        "channel.sale_committed",
        json!({"receipt_no": "R-1", "lines": [{"sku": "MUG-01", "qty": 2}, {"sku": "TEE-01", "qty": 2}]}),
    );
    emit(
        "shopcraft",
        "channel.return_restocked",
        json!({"receipt_no": "R-0", "lines": [{"sku": "MUG-01", "qty": 1}]}),
    );
    emit(
        "subshopcraft",
        "channel.sale_committed",
        json!({"sub_number": "S-1", "plan_sku": "PLAN-PRO"}),
    );
    emit(
        "webshopcraft",
        "channel.stock_reserved",
        json!({"order_no": "W-2"}),
    );
    emit(
        "webshopcraft",
        "channel.sale_committed",
        json!({"order_no": "W-3"}),
    );
    let ctx = Ctx {
        store: &store,
        bus: Some(&bus),
    };
    let out = dispatch(&ctx, Command::InboxDrain)?;
    assert_eq!(out["drained"], 5);
    assert_eq!(out["rejected"], 2);
    assert_eq!(out["stock_moves"], 3);
    // 10 - 2 - 1 + 1 returned
    assert_eq!(store.get_item("MUG-01")?.qty_on_hand, 8);
    assert_eq!(store.get_item("MUG-01")?.unit_cost_cents, 400);
    assert_eq!(store.get_item("TEE-01")?.qty_on_hand, 1);
    let failed = bus
        .history(APP, craft_biz::bus::EventState::Failed, 10)
        .map_err(|e| StockError::Invalid(e.to_string()))?;
    assert!(failed.iter().any(|e| e
        .error
        .as_deref()
        .is_some_and(|r| r.contains("insufficient stock for TEE-01"))));
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn lots_writedown_reorder_and_csv_import() -> Result<()> {
    let store = Store::open_in_memory()?;
    let csv = "sku,name,ean,unit,location,qty_on_hand,min_stock,unit_cost_cents,ekr_account\n\
                   PASTE-01,\"Solder Paste\",4001,jar,C-02,3,5,2000,1600\n";
    assert_eq!(store.import_csv(csv)?, 1);

    let (_mv, lot) =
        store.receive_lot("PASTE-01", 2, 2000, "LOT-2026-A", "2026-11-20", "PO-LOT")?;
    assert_eq!(lot.lot_no, "LOT-2026-A");
    assert_eq!(store.list_lots(Some("PASTE-01"))?.len(), 1);
    assert_eq!(store.expiring_lots(30)?.len(), 1);

    // Niederstwertprinzip: write-up rejected, write-down accepted
    assert!(store.writedown("PASTE-01", 2500, "invalid up").is_err());
    let wd = store.writedown("PASTE-01", 1500, "shelf-life discount")?;
    assert_eq!(wd.kind, "writedown");
    assert_eq!(store.get_item("PASTE-01")?.unit_cost_cents, 1500);

    let plan = store.reorder_plan()?;
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].suggested_qty, 5);

    let found = store.find_by_code("4001")?;
    assert_eq!(found.sku, "PASTE-01");
    let ctx = Ctx {
        store: &store,
        bus: None,
    };
    let scanned = dispatch(
        &ctx,
        Command::Scan {
            code: "4001".into(),
            action: "issue".into(),
            qty: 1,
            unit_cost_cents: None,
            reference: "USB-SCAN".into(),
        },
    )?;
    assert_eq!(scanned["item"]["qty_on_hand"], 4);
    Ok(())
}
