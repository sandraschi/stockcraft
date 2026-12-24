# Changelog

## Unreleased
- A shop sale, return or pick-list request from the bus changes the stock at most once. The event's id is saved in the same write as its changes (table `bus_applied_events`), so an event that is still waiting after a lost acknowledgement, or that a second program picks up, is only acknowledged. `stock_inbox_drain` reports `repeated` for those and `unsettled` for ids it could not move out of the inbox. craft-biz and craft-biz-ui are at v0.3.10.
- New: days of cover. `stockcraft forecast` (tool `stock_forecast`, Stock > Days of cover and order dates) shows per item the units sold per day, the day the stock runs out, the day to order by and a proposed quantity in whole packs, most urgent first. The rate counts only days on which the item was in stock, and reversed issues are not sales. An item in stock on fewer than 7 days gets no rate and no proposal. Season and campaigns are not considered yet.
- New: reorder settings per item, `stockcraft item-planning` (tool `stock_item_planning`): lead time, pack size, supplier, days one order should cover, safety days, purpose (sale, part, consumable) and group.
- New: `stockcraft calendar` (tool `stock_calendar`): nationwide public holidays and shopping seasons of Austria and Germany for a year, with Easter computed. School holidays and holidays of single federal states are not included.
- Every stock change is saved whole or not at all: goods in, goods out, transfer, reversal, lot receipt, write-down, stocktake commit, pick-list commit and each shop sale or return from the bus. A failure halfway no longer leaves a quantity changed without its ledger line, and a shop sale that fails on a later line moves no line.
- Reversing a goods receipt or an issue now also takes its value back, so the average cost and the stock value are what they were before the reversed movement.
- When the app, the CLI and the MCP server have the same file open, a write waits up to five seconds for the other program instead of failing at once, and reads the quantity only after it has the lock.
- Inventory view runs on the shared `craft_biz_ui::resource` screen: sortable columns, Copy CSV, row count, a detail pane for the selected SKU, Receive / Issue / Transfer / Edit for the selected row (toolbar and detail pane), double-click to edit. The inline + and - buttons per row are gone. The scanner bar wraps in a narrow window. craft-biz and craft-biz-ui are at v0.3.9.
- The last English-only and German-only texts in the app window follow the language switch: the stocktake page and nav entry, the reverse and stocktake confirmations, the pick-list line count and the titles of scan, pick, count, bus and demo runs.

## 0.3.0 (2026-11-15) - Tier 6
- Added USB-HID barcode/EAN & SKU scan (`stock_scan` MCP tool, `stockcraft scan` CLI, and live Barcode/EAN scan bar in `stockcraft-app`).
- Added `StockCraft` to `craft-showcase` (`web/data/all-apps.json`, `web/index.html`, and interactive `StockCraft` tab in `craft-showcase-wasm`).

## 0.2.0 (2026-11-15) - Tier 5
- Added batch/lot & MHD expiry tracking in FEFO order (`stock_lot_receive`, `stock_lots`, `stock_expiring_lots`) + **Lots & MHD** view in `stockcraft-app`.
- Added *Niederstwertprinzip* write-downs (`stock_writedown`) emitting `stock.inventory_adjusted` to `buchcraft`.
- Added reorder planning (`stock_reorder_plan`) with optional `stock.reorder_requested` bus emission.
- Added CSV import (`stock_import_csv` / `stockcraft import-csv`) and `File > Import CSV...`.
- Added `SuiteApp::info()`, `craft_biz_ui::coverage` test verifying all 25 MCP tools are covered in the UI, and extensive `HELP.md` user guide.

## 0.1.0 (2026-11-15) - Tiers 1-4
- Initial L1/L2/L3 implementation (`stockcraft-core`, `stockcraft-mcp`, `stockcraft-app`).
- `craft-biz-ui` `SuiteApp` + `Shell` desktop workstation (Craft Menu Bar Standard, `Ctrl+K` palette, Signals dock, DE/EN, dark/light, `--smoke`, `--screenshot`).
- Pick lists, CSV export, `craft-biz` bus inbox drain, `tools --markdown` and `docs/TOOLS.md` sync test.
