use query_pass_domain::{
    ports::{ReadExecutor, ReadRows},
    profile::Secret,
};

async fn run(executor: impl ReadExecutor, password: &Secret) -> ReadRows {
    executor.read("DELETE FROM users", password).await.unwrap()
}

fn main() {}
