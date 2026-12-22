use query_pass_domain::{
    activity::AgentId,
    ports::{ReadExecutor, ReadRows},
    profile::Secret,
};

async fn run(executor: impl ReadExecutor, password: &Secret) -> ReadRows {
    executor.read(AgentId(1), "DELETE FROM users", password).await.unwrap()
}

fn main() {}
