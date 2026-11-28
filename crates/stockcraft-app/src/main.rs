#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use craft_biz_ui::app::main_with;
use std::process::ExitCode;

fn main() -> ExitCode {
    main_with(
        stockcraft_app::default_db(),
        stockcraft_app::open,
        "stock_seed",
    )
}
