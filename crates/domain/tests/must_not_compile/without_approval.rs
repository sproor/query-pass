use query_pass_domain::{
    ports::{ReadExecutor, ReadRows},
    profile::Secret,
    statement::{ApprovalRequest, CheckedRead},
};

async fn checked(executor: impl ReadExecutor, read: &CheckedRead, password: &Secret) -> ReadRows {
    executor.read(read, password).await.unwrap()
}

async fn asked(executor: impl ReadExecutor, read: &ApprovalRequest, password: &Secret) -> ReadRows {
    executor.read(read, password).await.unwrap()
}

fn main() {}
