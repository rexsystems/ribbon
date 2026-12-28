//! The panel's timezone (APP_TIMEZONE). Pterodactyl evaluates schedule cron
//! expressions and renders API timestamps in this zone; data is stored in UTC.

use once_cell::sync::OnceCell;

static APP_TZ: OnceCell<chrono_tz::Tz> = OnceCell::new();

/// Sets the zone once at startup. Unknown names fall back to UTC with a warning.
pub fn init(name: &str) {
    let tz = parse(name).unwrap_or_else(|| {
        tracing::warn!(timezone = name, "unknown APP_TIMEZONE, using UTC");
        chrono_tz::UTC
    });
    let _ = APP_TZ.set(tz);
}

pub fn parse(name: &str) -> Option<chrono_tz::Tz> {
    let name = name.trim();
    if name.is_empty() {
        return Some(chrono_tz::UTC);
    }
    name.parse().ok()
}

pub fn get() -> chrono_tz::Tz {
    APP_TZ.get().copied().unwrap_or(chrono_tz::UTC)
}
