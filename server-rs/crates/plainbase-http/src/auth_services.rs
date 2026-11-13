//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/AuthServices.kt`.

use std::{fmt, sync::Arc};

use plainbase_domain::service::{AdminFacade, LoginService, SessionService, SetupService};

use crate::LoginRateLimiter;

/// One auth graph shared by routes, cookie extraction and harnesses. Admin mutations remain behind the
/// manage-gated facade; session, login and setup are credential services used by public routes.
pub struct AuthServices {
    pub session: Arc<SessionService>,
    pub login: Arc<LoginService>,
    pub setup: Arc<SetupService>,
    pub admin: Arc<dyn AdminFacade>,
    pub rate_limiter: Arc<LoginRateLimiter>,
}

impl fmt::Debug for AuthServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthServices").finish_non_exhaustive()
    }
}
