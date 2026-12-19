//! Browser adapter trait and baseline runtime implementations (`R0`).

pub mod cdp;
pub mod types;
pub mod ws;

pub use cdp::{
    CdpAdapter, build_cdp_request, build_chrome_args, parse_cdp_response, parse_devtools_ws_url,
    parse_target_ws_url,
};
pub use types::{
    AdapterError, BoxFuture, BrowserAdapter, LifecycleTimings, TrialOutcome, TrialRequest,
    WireCounters,
};
pub use ws::{WsClient, WsEndpoint, parse_ws_url};
