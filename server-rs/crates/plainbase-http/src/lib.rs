//! The HTTP server and its REST and MCP adapters.

#![forbid(unsafe_code)]

pub mod mcp;
pub mod routes;

mod auth_services;
mod csrf_guard;
mod guarded_application_factory;
mod http_call_admission;
mod http_server;
mod login_rate_limiter;
mod managed_http_policy;
mod principal_extraction;
mod route_context;
mod secure_context;
mod security_assembly;
mod shell_security_headers;
mod transport_settings;

pub use auth_services::*;
pub use csrf_guard::*;
pub use guarded_application_factory::*;
pub use http_call_admission::*;
pub use http_server::*;
pub use login_rate_limiter::*;
pub use managed_http_policy::*;
pub use principal_extraction::*;
pub use route_context::*;
pub use secure_context::*;
pub use security_assembly::*;
pub use shell_security_headers::*;
pub use transport_settings::*;
