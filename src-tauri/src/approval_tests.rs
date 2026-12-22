use std::sync::atomic::{AtomicUsize, Ordering};

use query_pass_domain::{
    profile::{Connection, ConnectionSettings, Environment, Profile, ProfileId, Tls},
    schema::{Catalog, ServerInfo, TableNames},
    statement::{ApprovalRequest, CheckedRead, ReadStatement},
};
use tokio::time::sleep;

use super::*;

/// Counts what a window would do.
#[derive(Clone, Default)]
struct Shown {
    opened: Arc<AtomicUsize>,
    notified: Arc<AtomicUsize>,
    settled: Arc<AtomicUsize>,
    closed: Arc<AtomicUsize>,
    is_broken: bool,
}

impl Screen for Shown {
    fn open(&self) -> bool {
        self.opened.fetch_add(1, Ordering::SeqCst);
        // A real one needs a moment, and more questions can come meanwhile.
        std::thread::sleep(Duration::from_millis(50));
        !self.is_broken
    }

    fn notify(&self, _id: EntryId) {
        self.notified.fetch_add(1, Ordering::SeqCst);
    }

    fn settled(&self, _id: EntryId) {
        self.settled.fetch_add(1, Ordering::SeqCst);
    }

    fn close(&self) {
        self.closed.fetch_add(1, Ordering::SeqCst);
    }
}

impl Shown {
    fn counts(&self) -> (usize, usize, usize) {
        let load = |count: &AtomicUsize| count.load(Ordering::SeqCst);
        (load(&self.opened), load(&self.settled), load(&self.closed))
    }
}

fn desk() -> (Desk, Shown) {
    let (desk, shown) = (Desk::default(), Shown::default());
    desk.use_screen(shown.clone());
    (desk, shown)
}

fn question() -> ApprovalQuestion {
    let catalog = Catalog {
        table_names: TableNames::CaseSensitive,
        read_only: false,
        server: ServerInfo::default(),
        databases: Vec::new(),
    };
    let settings = ConnectionSettings {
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
    let statement = ReadStatement::parse("SELECT 1").unwrap();
    let read = CheckedRead::new(statement, &catalog, None).unwrap();
    let profile = Profile {
        connection: Connection::new(settings).unwrap(),
        catalog,
    };
    ApprovalQuestion {
        agent_id: AgentId(1),
        agent: "sample agent".to_owned(),
        request: ApprovalRequest::new(&profile, read),
        is_unmasked: false,
        touches_masked: false,
    }
}

/// Asks in the background, each time as another agent.
fn ask(desk: &Desk, id: i64) -> tokio::task::JoinHandle<Approval> {
    ask_as(desk, id, u64::try_from(id).unwrap())
}

fn ask_as(desk: &Desk, id: i64, agent: u64) -> tokio::task::JoinHandle<Approval> {
    let desk = desk.clone();
    let question = ApprovalQuestion {
        agent_id: AgentId(agent),
        ..question()
    };
    tokio::spawn(async move { desk.ask(EntryId(id), &question).await })
}

async fn wait_for_cards(desk: &Desk, count: usize) {
    let waiting = async {
        while desk.cards().len() != count {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(Duration::from_secs(5), waiting).await.unwrap();
}

fn states(desk: &Desk) -> Vec<(i64, CardState)> {
    let cards = desk.cards().into_iter();
    cards.map(|card| (card.id.0, card.state)).collect()
}

#[tokio::test]
async fn several_questions_are_answered_apart_and_keep_their_places() {
    let (desk, shown) = desk();
    let mut asked = Vec::new();
    for id in 1..=3 {
        asked.push(ask(&desk, id));
        wait_for_cards(&desk, asked.len()).await;
    }
    sleep(APPROVE_LOCK).await;

    assert!(desk.answer(EntryId(2), true));
    assert!(desk.answer(EntryId(1), false));
    use CardState::{Approved, Refused, Waiting};
    assert_eq!(states(&desk), [(1, Refused), (2, Approved), (3, Waiting)]);
    // A new one goes to the end.
    let fourth = ask(&desk, 4);
    wait_for_cards(&desk, 4).await;
    assert_eq!(states(&desk)[3], (4, Waiting));
    assert_eq!(shown.counts(), (1, 2, 0));
    assert_eq!(shown.notified.load(Ordering::SeqCst), 4);

    // A second answer changes nothing.
    assert!(!desk.answer(EntryId(1), true));
    assert!(desk.answer(EntryId(4), false) && desk.answer(EntryId(3), true));
    assert_eq!(shown.counts(), (1, 4, 1), "the window closes with the last");
    assert!(desk.cards().is_empty());

    let mut approvals = Vec::new();
    for task in asked {
        approvals.push(task.await.unwrap());
    }
    let expected = [Approval::Refused, Approval::Approved, Approval::Approved];
    assert_eq!(approvals, expected);
    assert_eq!(fourth.await.unwrap(), Approval::Refused);
}

#[tokio::test]
async fn an_approval_in_the_first_second_does_not_count() {
    let (desk, _) = desk();
    let asked = ask(&desk, 1);
    wait_for_cards(&desk, 1).await;

    assert!(!desk.answer(EntryId(1), true));
    assert!(desk.is_waiting());
    // Refusing is always possible.
    assert!(desk.answer(EntryId(1), false));
    assert_eq!(asked.await.unwrap(), Approval::Refused);
}

#[tokio::test(start_paused = true)]
async fn no_answer_in_two_minutes_is_a_refusal_and_a_late_one_is_ignored() {
    let (desk, shown) = desk();
    let other = ask(&desk, 1);
    wait_for_cards(&desk, 1).await;
    sleep(Duration::from_secs(60)).await;
    let asked = ask(&desk, 2);
    wait_for_cards(&desk, 2).await;

    assert_eq!(other.await.unwrap(), Approval::Expired);
    assert_eq!(
        states(&desk),
        [(1, CardState::Expired), (2, CardState::Waiting)]
    );
    assert!(!desk.answer(EntryId(1), true));

    assert_eq!(asked.await.unwrap(), Approval::Expired);
    assert!(desk.cards().is_empty());
    assert_eq!(shown.counts(), (1, 2, 1));
}

#[tokio::test]
async fn closing_the_window_or_the_app_refuses_everything() {
    let (desk, _) = desk();
    let (first, second) = (ask(&desk, 1), ask(&desk, 2));
    wait_for_cards(&desk, 2).await;

    desk.refuse_all();

    assert_eq!(first.await.unwrap(), Approval::Refused);
    assert_eq!(second.await.unwrap(), Approval::Refused);
}

#[tokio::test]
async fn an_agent_that_gives_up_takes_its_question_back() {
    let (desk, shown) = desk();
    let (first, second) = (ask(&desk, 1), ask(&desk, 2));
    wait_for_cards(&desk, 2).await;

    first.abort();
    assert!(first.await.is_err());

    assert_eq!(
        states(&desk)
            .iter()
            .find(|(id, _)| *id == 1)
            .map(|(_, state)| *state),
        Some(CardState::Cancelled)
    );
    assert!(!desk.answer(EntryId(1), false));
    second.abort();
    assert!(second.await.is_err());
    assert_eq!(shown.counts(), (1, 2, 1));
}

#[tokio::test]
async fn a_question_that_comes_while_the_window_closes_opens_a_new_one() {
    let (desk, shown) = desk();
    let old = ask(&desk, 1);
    wait_for_cards(&desk, 1).await;
    desk.refuse_all();
    old.await.unwrap();
    let asked = ask(&desk, 2);
    wait_for_cards(&desk, 1).await;

    assert_eq!(shown.counts().0, 1, "the old window is still there");
    // Only now it is really gone.
    desk.window_gone();

    assert_eq!(shown.counts().0, 2);
    assert!(desk.answer(EntryId(2), false));
    asked.await.unwrap();
    desk.window_gone();
    assert_eq!(shown.counts().0, 2, "nothing waits any more");
}

#[tokio::test]
async fn without_a_window_nothing_is_approved() {
    let broken = Desk::default();
    broken.use_screen(Shown {
        is_broken: true,
        ..Shown::default()
    });
    assert_eq!(
        broken.ask(EntryId(1), &question()).await,
        Approval::NotAsked
    );
    assert!(!broken.is_waiting());

    let without = Desk::default();
    assert_eq!(
        without.ask(EntryId(1), &question()).await,
        Approval::NotAsked
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn questions_at_the_same_moment_open_one_window() {
    let (desk, shown) = desk();
    let asked: Vec<_> = (1..=8).map(|id| ask(&desk, id)).collect();
    wait_for_cards(&desk, 8).await;
    sleep(Duration::from_millis(100)).await;

    assert_eq!(shown.counts().0, 1);
    desk.refuse_all();
    for task in asked {
        assert_eq!(task.await.unwrap(), Approval::Refused);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_that_fails_leaves_nobody_waiting() {
    let desk = Desk::default();
    desk.use_screen(Shown {
        is_broken: true,
        ..Shown::default()
    });
    let asked: Vec<_> = (1..=4).map(|id| ask(&desk, id)).collect();

    for task in asked {
        assert_eq!(task.await.unwrap(), Approval::NotAsked);
    }
    assert!(!desk.is_waiting());
}

#[tokio::test]
async fn one_agent_cannot_fill_the_window() {
    let (desk, shown) = desk();
    let mut asked: Vec<_> = (1..=3).map(|id| ask_as(&desk, id, 1)).collect();
    wait_for_cards(&desk, 3).await;

    let refused = ask_as(&desk, 4, 1).await.unwrap();

    assert_eq!(refused, Approval::TooMany);
    assert_eq!(desk.cards().len(), 3);
    assert_eq!(shown.notified.load(Ordering::SeqCst), 3);
    // Another agent still has a place, and an answer makes one for the first.
    asked.push(ask_as(&desk, 5, 2));
    wait_for_cards(&desk, 4).await;
    assert!(desk.answer(EntryId(1), false));
    asked.push(ask_as(&desk, 6, 1));
    wait_for_cards(&desk, 5).await;
    desk.refuse_all();
    for task in asked {
        assert_eq!(task.await.unwrap(), Approval::Refused);
    }
}

#[tokio::test]
async fn all_agents_together_have_ten_places() {
    let (desk, _) = desk();
    let limit = i64::try_from(WAITING).unwrap();
    let asked: Vec<_> = (1..=limit).map(|id| ask(&desk, id)).collect();
    wait_for_cards(&desk, WAITING).await;

    assert_eq!(ask(&desk, 50).await.unwrap(), Approval::TooMany);

    desk.refuse_all();
    for task in asked {
        assert_eq!(task.await.unwrap(), Approval::Refused);
    }
}

#[tokio::test]
async fn asking_and_giving_up_in_a_loop_does_not_fill_the_window() {
    let (desk, _) = desk();
    let other = ask(&desk, 1000);
    wait_for_cards(&desk, 1).await;

    let mut refusals = 0;
    for id in 1..=60 {
        let before = desk.cards().len();
        let asked = ask_as(&desk, id, 1);
        while desk.cards().len() == before && !asked.is_finished() {
            sleep(Duration::from_millis(1)).await;
        }
        asked.abort();
        refusals += usize::from(asked.await.is_ok_and(|end| end == Approval::TooMany));
    }

    assert_eq!(desk.cards().len(), CARDS);
    assert!(refusals > 0);
    assert!(
        desk.answer(EntryId(1000), false),
        "the other one still works"
    );
    assert_eq!(other.await.unwrap(), Approval::Refused);
}

/// Otherwise the agent has given up when the user approves, and the user has worked for nothing.
#[test]
fn an_answer_comes_before_an_agent_gives_up() {
    use query_pass_application::agent::{ANSWER_LIMIT as READING, PREPARE_LIMIT};

    // `START_LIMIT` of `query-pass-mcp`, when the app was closed.
    let start = Duration::from_secs(15);
    let longest = start + PREPARE_LIMIT + ANSWER_LIMIT + READING;

    let guide = include_str!("../../docs/agents.md");
    let limit = guide
        .lines()
        .find_map(|line| line.strip_prefix("tool_timeout_sec = "));
    let limit = Duration::from_secs(limit.unwrap().parse().unwrap());
    assert!(longest < limit, "{longest:?}");
}
