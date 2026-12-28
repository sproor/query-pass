use std::time::{Duration, Instant, SystemTime};

use crate::{activity::AgentId, profile::ProfileId};

use super::ApprovalRequest;

/// How long an agent may read without a question.
pub const PERMIT_LASTS: Duration = Duration::from_secs(60 * 60);

/// Two clocks, because each has a flaw: `wall` can be set back, and `steady` stands still while
/// the computer sleeps.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    pub wall: SystemTime,
    pub steady: Instant,
}

impl Moment {
    fn since(self, earlier: Self) -> Duration {
        let wall = self.wall.duration_since(earlier.wall).unwrap_or_default();
        wall.max(self.steady.saturating_duration_since(earlier.steady))
    }
}

/// The user does not want to be asked about one agent on one connection for a while.
#[derive(Debug, Clone)]
pub struct Permit {
    agent_id: AgentId,
    /// What the agent calls itself.
    pub agent: String,
    /// The connection and the server behind it, as the user has seen them. If one of them is
    /// different, the user has allowed something else.
    seen: ApprovalRequest,
    given: Moment,
}

impl Permit {
    /// `None` if it is over.
    pub fn left(&self, now: Moment) -> Option<Duration> {
        let left = PERMIT_LASTS.checked_sub(now.since(self.given));
        left.filter(|left| !left.is_zero())
    }

    /// The name of its connection.
    pub fn connection(&self) -> &str {
        &self.seen.connection().settings().name
    }

    /// The same agent and connection, whatever has changed about it.
    fn is_about(&self, agent: AgentId, request: &ApprovalRequest) -> bool {
        self.agent_id == agent && self.seen.connection().id() == request.connection().id()
    }

    fn is_for(&self, agent: AgentId, request: &ApprovalRequest) -> bool {
        let server = |request: &ApprovalRequest| request.statement().shape().server_uuid.clone();
        self.agent_id == agent
            && self.seen.connection() == request.connection()
            && server(&self.seen) == server(request)
    }
}

/// All permits. They live in memory only, so after a restart every agent has to ask again.
#[derive(Debug, Default)]
pub struct Permits(Vec<Permit>);

impl Permits {
    /// The user has seen this question of the agent and wants no more of them. Replaces what the
    /// agent had on this connection.
    pub fn give(&mut self, agent_id: AgentId, agent: &str, seen: &ApprovalRequest, now: Moment) {
        self.forget(|permit| permit.is_about(agent_id, seen));
        self.0.push(Permit {
            agent_id,
            agent: agent.to_owned(),
            seen: seen.clone(),
            given: now,
        });
    }

    /// Whether the agent may read. A permit from before a change of the connection or its server
    /// ends here, so nobody is told that it still counts.
    pub fn allow(&mut self, agent: AgentId, request: &ApprovalRequest, now: Moment) -> bool {
        self.forget(|permit| {
            let is_changed = permit.is_about(agent, request) && !permit.is_for(agent, request);
            is_changed || permit.left(now).is_none()
        });
        self.cover(agent, request, now)
    }

    /// The same for a question from before. It can be older than the permit, so it ends none.
    pub fn cover(&self, agent: AgentId, request: &ApprovalRequest, now: Moment) -> bool {
        let mut valid = self.0.iter().filter(|permit| permit.left(now).is_some());
        valid.any(|permit| permit.is_for(agent, request))
    }

    /// Those that are over are gone for good.
    pub fn valid(&mut self, now: Moment) -> &[Permit] {
        self.0.retain(|permit| permit.left(now).is_some());
        &self.0
    }

    /// The agent has gone. Its number never comes back. Returns whether it had a permit.
    pub fn forget_agent(&mut self, agent: AgentId) -> bool {
        self.forget(|permit| permit.agent_id == agent)
    }

    /// The user has changed or deleted the connection. Returns whether there was a permit for it.
    pub fn forget_connection(&mut self, id: &ProfileId) -> bool {
        self.forget(|permit| permit.seen.connection().id() == id)
    }

    pub fn withdraw_all(&mut self) {
        self.0.clear();
    }

    fn forget(&mut self, is_over: impl Fn(&Permit) -> bool) -> bool {
        let before = self.0.len();
        self.0.retain(|permit| !is_over(permit));
        self.0.len() < before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        profile::{Connection, ConnectionSettings, Environment, Profile, Tls},
        schema::{Catalog, ServerInfo, TableNames},
        statement::{CheckedRead, ReadStatement},
    };

    const AGENT: AgentId = AgentId(1);
    const MINUTE: Duration = Duration::from_secs(60);

    fn seen(server: &str, change: impl FnOnce(&mut ConnectionSettings)) -> ApprovalRequest {
        let mut settings = ConnectionSettings {
            id: ProfileId("main".to_owned()),
            name: "Main".to_owned(),
            environment: Environment::Prod,
            host: "db.example.com".to_owned(),
            port: 3306,
            user: "app_user".to_owned(),
            tunnel: None,
            tls: Tls::Off,
            available_to_agents: true,
        };
        change(&mut settings);
        let catalog = Catalog {
            table_names: TableNames::CaseSensitive,
            read_only: false,
            server: ServerInfo {
                uuid: server.to_owned(),
                ..ServerInfo::default()
            },
            databases: Vec::new(),
        };
        let statement = ReadStatement::parse("SELECT 1").unwrap();
        let read = CheckedRead::new(statement, &catalog, None).unwrap();
        let profile = Profile {
            connection: Connection::new(settings).unwrap(),
            catalog,
        };
        ApprovalRequest::new(&profile, read)
    }

    fn main() -> ApprovalRequest {
        seen("one", |_| {})
    }

    fn start() -> Moment {
        Moment {
            wall: SystemTime::UNIX_EPOCH + 1000 * MINUTE,
            steady: Instant::now(),
        }
    }

    /// Both clocks go on.
    fn after(moment: Moment, minutes: u32) -> Moment {
        Moment {
            wall: moment.wall + minutes * MINUTE,
            steady: moment.steady + minutes * MINUTE,
        }
    }

    #[test]
    fn a_permit_is_for_one_agent_on_one_connection_to_one_server() {
        let start = start();
        let mut permits = Permits::default();
        assert!(!permits.allow(AGENT, &main(), start));

        permits.give(AGENT, "agent", &main(), start);

        assert!(permits.allow(AGENT, &main(), start));
        assert!(!permits.allow(AgentId(2), &main(), start));
        for other in [
            seen("two", |_| {}),
            seen("one", |settings| {
                settings.id = ProfileId("other".to_owned())
            }),
            seen("one", |settings| {
                settings.host = "other.example.com".to_owned()
            }),
            seen("one", |settings| settings.port = 3307),
            seen("one", |settings| settings.user = "other_user".to_owned()),
            seen("one", |settings| settings.tunnel = Some("gate".to_owned())),
        ] {
            assert!(!permits.cover(AGENT, &other, start), "{other:?}");
            assert!(permits.cover(AGENT, &main(), start));
        }
    }

    #[test]
    fn a_question_about_something_else_ends_the_permit_that_does_not_count_any_more() {
        let start = start();
        let mut permits = Permits::default();
        permits.give(AGENT, "agent", &main(), start);
        let other = seen("one", |settings| {
            settings.id = ProfileId("other".to_owned())
        });
        permits.give(AGENT, "agent", &other, start);
        assert_eq!(permits.valid(start).len(), 2);

        assert!(!permits.allow(AgentId(2), &seen("two", |_| {}), start));
        assert_eq!(permits.valid(start).len(), 2, "another agent ends nothing");
        assert!(!permits.allow(AGENT, &seen("two", |_| {}), start));
        assert!(!permits.allow(AGENT, &main(), start));
        assert!(permits.allow(AGENT, &other, start));

        // A new one takes the place of the old one, so the user never sees two for one connection.
        permits.give(AGENT, "agent", &main(), start);
        permits.give(AGENT, "agent", &seen("two", |_| {}), start);
        assert_eq!(permits.valid(start).len(), 2);
    }

    #[test]
    fn a_permit_ends_by_itself_and_on_demand() {
        let start = start();
        let mut permits = Permits::default();
        permits.give(AGENT, "agent", &main(), start);
        assert!(permits.allow(AGENT, &main(), after(start, 59)));

        // A second one replaces the first and begins a new hour.
        permits.give(AGENT, "agent", &main(), after(start, 30));
        let valid = permits.valid(after(start, 70));
        assert_eq!(valid.len(), 1);
        assert_eq!(valid[0].left(after(start, 70)), Some(20 * MINUTE));
        assert!(!permits.allow(AGENT, &main(), after(start, 90)));
        assert!(permits.valid(after(start, 90)).is_empty());

        permits.give(AGENT, "agent", &main(), start);
        permits.give(AgentId(2), "other", &main(), start);
        assert!(permits.forget_agent(AGENT));
        assert!(!permits.forget_agent(AGENT));
        assert!(!permits.allow(AGENT, &main(), start));
        assert!(permits.allow(AgentId(2), &main(), start));

        assert!(!permits.forget_connection(&ProfileId("other".to_owned())));
        assert!(permits.forget_connection(&ProfileId("main".to_owned())));
        assert!(!permits.allow(AgentId(2), &main(), start));

        permits.give(AGENT, "agent", &main(), start);
        permits.withdraw_all();
        assert!(!permits.allow(AGENT, &main(), start));
    }

    #[test]
    fn neither_a_changed_clock_nor_sleep_makes_a_permit_longer() {
        let start = start();
        let mut permits = Permits::default();
        permits.give(AGENT, "agent", &main(), start);

        // The clock goes back by three hours in the tenth minute.
        let set_back = |minutes| Moment {
            wall: start.wall + minutes * MINUTE - 180 * MINUTE,
            steady: start.steady + minutes * MINUTE,
        };
        assert!(permits.allow(AGENT, &main(), set_back(59)));
        assert!(!permits.allow(AGENT, &main(), set_back(60)));
        // It does not come back when the clock passes the start again.
        assert!(!permits.allow(AGENT, &main(), set_back(181)));

        permits.give(AGENT, "agent", &main(), start);
        let slept = Moment {
            wall: start.wall + 60 * MINUTE,
            steady: start.steady + MINUTE,
        };
        assert!(!permits.allow(AGENT, &main(), slept));
        assert!(!permits.allow(AGENT, &main(), start));
    }
}
