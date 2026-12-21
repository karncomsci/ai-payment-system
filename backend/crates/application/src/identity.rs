use std::time::SystemTime;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Channel {
    Web,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum ChannelBinding {
    Web,
}

impl ChannelBinding {
    fn channel(self) -> Channel {
        match self {
            Self::Web => Channel::Web,
        }
    }
}

/// Transport code supplies the session ID from the server-side cookie lookup.
/// Client-provided resource IDs are unrelated.
pub struct VerifiedIdentity<'a> {
    pub session_id: &'a str,
    pub binding: ChannelBinding,
}

/// Stored session data loaded by the backend.
pub struct Session<'a> {
    pub id: &'a str,
    pub owner_id: &'a str,
    pub binding: ChannelBinding,
    pub expires_at: SystemTime,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct SessionScope<'a> {
    pub session_id: &'a str,
    pub owner_id: &'a str,
    pub channel: Channel,
}

pub struct Principal<'a> {
    scope: SessionScope<'a>,
    expires_at: SystemTime,
}

impl<'a> Session<'a> {
    pub fn authorize(
        &self,
        identity: VerifiedIdentity<'_>,
        now: SystemTime,
    ) -> Option<Principal<'a>> {
        if now >= self.expires_at
            || self.id != identity.session_id
            || self.binding != identity.binding
        {
            return None;
        }

        Some(Principal {
            scope: SessionScope {
                session_id: self.id,
                owner_id: self.owner_id,
                channel: self.binding.channel(),
            },
            expires_at: self.expires_at,
        })
    }
}

impl Principal<'_> {
    pub(crate) fn active_scope(&self, now: SystemTime) -> Option<SessionScope<'_>> {
        (now < self.expires_at).then_some(self.scope)
    }

    pub fn can_access(&self, resource: SessionScope<'_>, now: SystemTime) -> bool {
        self.active_scope(now) == Some(resource)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    fn session() -> Session<'static> {
        Session {
            id: "session-1",
            owner_id: "owner-1",
            binding: ChannelBinding::Web,
            expires_at: UNIX_EPOCH + Duration::from_secs(60),
        }
    }

    fn identity(session_id: &'static str) -> VerifiedIdentity<'static> {
        VerifiedIdentity {
            session_id,
            binding: ChannelBinding::Web,
        }
    }

    #[test]
    fn web_cookie_session_expires_at_the_deadline() {
        let session = session();
        let last_valid = session.expires_at - Duration::from_millis(1);
        assert!(
            session
                .authorize(identity("session-1"), last_valid)
                .is_some()
        );
        assert!(
            session
                .authorize(identity("session-1"), session.expires_at)
                .is_none()
        );
    }

    #[test]
    fn rejects_identity_from_another_session() {
        let web = session();
        assert!(web.authorize(identity("session-2"), UNIX_EPOCH).is_none());
    }

    #[test]
    fn principal_cannot_access_another_owner_or_session_or_outlive_its_session() {
        let session = session();
        let principal = session
            .authorize(identity("session-1"), UNIX_EPOCH)
            .unwrap();
        let own_resource = SessionScope {
            session_id: "session-1",
            owner_id: "owner-1",
            channel: Channel::Web,
        };
        assert!(principal.can_access(own_resource, UNIX_EPOCH));
        assert!(!principal.can_access(
            SessionScope {
                owner_id: "owner-2",
                ..own_resource
            },
            UNIX_EPOCH
        ));
        assert!(!principal.can_access(
            SessionScope {
                session_id: "session-2",
                ..own_resource
            },
            UNIX_EPOCH
        ));
        assert!(!principal.can_access(own_resource, session.expires_at));
    }
}
