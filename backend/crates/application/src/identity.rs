use std::time::SystemTime;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Channel {
    Web,
    Line,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum ChannelBinding<'a> {
    Web,
    Line {
        destination: &'a str,
        user_id: &'a str,
    },
}

impl ChannelBinding<'_> {
    fn channel(self) -> Channel {
        match self {
            Self::Web => Channel::Web,
            Self::Line { .. } => Channel::Line,
        }
    }
}

/// Transport code supplies the session ID from the server-side cookie lookup
/// or the verified LINE identity lookup. Client-provided resource IDs are unrelated.
pub struct VerifiedIdentity<'a> {
    pub session_id: &'a str,
    pub binding: ChannelBinding<'a>,
}

/// Stored session data loaded by the backend.
pub struct Session<'a> {
    pub id: &'a str,
    pub owner_id: &'a str,
    pub binding: ChannelBinding<'a>,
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

    const LINE: ChannelBinding<'_> = ChannelBinding::Line {
        destination: "oa-1",
        user_id: "user-1",
    };

    fn session(binding: ChannelBinding<'static>) -> Session<'static> {
        Session {
            id: "session-1",
            owner_id: "owner-1",
            binding,
            expires_at: UNIX_EPOCH + Duration::from_secs(60),
        }
    }

    fn identity(binding: ChannelBinding<'static>) -> VerifiedIdentity<'static> {
        VerifiedIdentity {
            session_id: "session-1",
            binding,
        }
    }

    #[test]
    fn web_cookie_session_expires_at_the_deadline() {
        let session = session(ChannelBinding::Web);
        let last_valid = session.expires_at - Duration::from_millis(1);
        assert!(
            session
                .authorize(identity(ChannelBinding::Web), last_valid)
                .is_some()
        );
        assert!(
            session
                .authorize(identity(ChannelBinding::Web), session.expires_at)
                .is_none()
        );
    }

    #[test]
    fn rejects_identity_from_another_channel_or_session() {
        let web = session(ChannelBinding::Web);
        let line = session(LINE);
        assert!(web.authorize(identity(LINE), UNIX_EPOCH).is_none());
        assert!(
            line.authorize(identity(ChannelBinding::Web), UNIX_EPOCH)
                .is_none()
        );
        let other_session = VerifiedIdentity {
            session_id: "session-2",
            binding: LINE,
        };
        assert!(line.authorize(other_session, UNIX_EPOCH).is_none());
    }

    #[test]
    fn line_identity_must_match_both_official_account_and_user() {
        let line = session(LINE);
        let different_account = identity(ChannelBinding::Line {
            destination: "oa-2",
            user_id: "user-1",
        });
        let different_user = identity(ChannelBinding::Line {
            destination: "oa-1",
            user_id: "user-2",
        });
        assert!(line.authorize(different_account, UNIX_EPOCH).is_none());
        assert!(line.authorize(different_user, UNIX_EPOCH).is_none());
        assert!(line.authorize(identity(LINE), UNIX_EPOCH).is_some());
    }

    #[test]
    fn principal_cannot_access_another_owner_session_or_channel_or_outlive_its_session() {
        let session = session(LINE);
        let principal = session.authorize(identity(LINE), UNIX_EPOCH).unwrap();
        let own_resource = SessionScope {
            session_id: "session-1",
            owner_id: "owner-1",
            channel: Channel::Line,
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
        assert!(!principal.can_access(
            SessionScope {
                channel: Channel::Web,
                ..own_resource
            },
            UNIX_EPOCH
        ));
        assert!(!principal.can_access(own_resource, session.expires_at));
    }
}
