//! Web tools for evo: read a public page as Markdown ([`fetch`]) and search
//! the web without a key ([`search`]: DuckDuckGo, then Exa, then Wikipedia).
//! Every connection is limited to public addresses ([`guard`]). Without the
//! default `tools` feature the crate is only that guard.

#[cfg(feature = "tools")]
pub mod extract;
#[cfg(feature = "tools")]
pub mod fetch;
pub mod guard;
#[cfg(feature = "tools")]
pub mod search;

#[cfg(feature = "tools")]
pub use fetch::{fetch, Page};
#[cfg(feature = "tools")]
pub use search::{search, Found, Query, SearchResult};
