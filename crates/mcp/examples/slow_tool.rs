//! Shows how long an agent waits for a tool, and whether it says that it gave up.
//!
//! The only tool answers after 150 seconds: longer than the 2 minutes a user has to approve a
//! query. Diagnostics go to stderr, stdout belongs to the protocol.

use std::{error::Error, time::Duration};

use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt, model::ProgressNotificationParam,
    service::RequestContext, tool, tool_handler, tool_router, transport::stdio,
};
use tokio::time::{Instant, interval_at, sleep};

const ANSWER_AFTER: Duration = Duration::from_secs(150);
const PROGRESS_EVERY: Duration = Duration::from_secs(10);
const ANSWER: &str = "The slow answer arrived.";

struct SlowServer;

#[tool_router]
impl SlowServer {
    #[tool(
        description = "Answers after 150 seconds. Call it once and wait for the answer.",
        annotations(read_only_hint = true)
    )]
    async fn slow_answer(&self, context: RequestContext<RoleServer>) -> Result<String, ErrorData> {
        let started = Instant::now();
        let progress = context.meta.get_progress_token();
        tracing::info!(
            client = ?context.client_info().map(|client| (client.name, client.version)),
            wants_progress = progress.is_some(),
            "called"
        );

        let mut ticks = interval_at(started + PROGRESS_EVERY, PROGRESS_EVERY);
        let answer = sleep(ANSWER_AFTER);
        tokio::pin!(answer);
        loop {
            tokio::select! {
                () = context.ct.cancelled() => {
                    tracing::info!(after = ?started.elapsed(), "cancelled by the client");
                    return Err(ErrorData::internal_error("cancelled", None));
                }
                () = &mut answer => {
                    tracing::info!(after = ?started.elapsed(), "answering");
                    return Ok(ANSWER.to_owned());
                }
                _ = ticks.tick() => {
                    let Some(token) = progress.clone() else { continue };
                    let step = ProgressNotificationParam::new(token, started.elapsed().as_secs_f64())
                        .with_total(ANSWER_AFTER.as_secs_f64())
                        .with_message("still waiting");
                    if let Err(error) = context.peer.notify_progress(step).await {
                        tracing::warn!(%error, "progress was not sent");
                    }
                }
            }
        }
    }
}

#[tool_handler]
impl ServerHandler for SlowServer {}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let service = SlowServer.serve(stdio()).await?;
    let reason = service.waiting().await?;
    tracing::info!(?reason, "the client closed the connection");
    Ok(())
}

#[cfg(test)]
mod tests {
    use rmcp::{
        RoleClient,
        model::{CallToolRequestParams, ClientRequest, Request},
        service::{PeerRequestOptions, RunningService},
    };
    use tokio::sync::mpsc;

    use super::*;

    /// `SlowServer` that also reports how its only call ended.
    struct Observed(mpsc::UnboundedSender<bool>);

    impl ServerHandler for Observed {
        async fn call_tool(
            &self,
            _request: CallToolRequestParams,
            context: RequestContext<RoleServer>,
        ) -> Result<rmcp::model::CallToolResponse, ErrorData> {
            let result = SlowServer.slow_answer(context).await;
            self.0.send(result.is_ok()).unwrap();
            let text = rmcp::model::ContentBlock::text(result?);
            Ok(rmcp::model::CallToolResult::success(vec![text]).into())
        }
    }

    async fn connect(server: impl ServerHandler) -> RunningService<RoleClient, ()> {
        let (server_side, client_side) = tokio::io::duplex(4096);
        tokio::spawn(async move { server.serve(server_side).await.unwrap().waiting().await });
        ().serve(client_side).await.unwrap()
    }

    // The clock of a paused runtime jumps over every pause, so the 150 seconds take no time.
    #[tokio::test(start_paused = true)]
    async fn the_answer_arrives_after_its_time() {
        let client = connect(SlowServer).await;
        let started = Instant::now();

        let answer = client
            .call_tool(CallToolRequestParams::new("slow_answer"))
            .await
            .unwrap();

        assert!(format!("{answer:?}").contains(ANSWER));
        assert!(started.elapsed() >= ANSWER_AFTER);
    }

    #[tokio::test(start_paused = true)]
    async fn the_tool_stops_when_the_client_cancels() {
        let (ended, mut how) = mpsc::unbounded_channel();
        let client = connect(Observed(ended)).await;
        let request = Request::new(CallToolRequestParams::new("slow_answer"));

        let call = client
            .send_cancellable_request(
                ClientRequest::CallToolRequest(request),
                PeerRequestOptions::no_options(),
            )
            .await
            .unwrap();
        sleep(Duration::from_secs(1)).await;
        call.cancel(None).await.unwrap();

        assert_eq!(how.recv().await, Some(false));
    }
}
