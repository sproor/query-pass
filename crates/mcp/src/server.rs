//! The MCP side: three tools that pass their question on and wait.

use std::time::Duration;

use query_pass_ipc::Call;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    handler::server::wrapper::Parameters,
    model::{
        CallToolResult, ContentBlock, Implementation, ProgressNotificationParam,
        ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use tokio::time::{Instant, interval_at};

use crate::{
    app::{Answer, App},
    tools::{
        DESCRIBE_TABLE, DescribeTableArguments, INSTRUCTIONS, LIST_TABLES, ListTablesArguments,
        QUERY, QueryArguments,
    },
};

/// Some agents give up on a tool that is silent for long.
const PROGRESS_EVERY: Duration = Duration::from_secs(10);

pub struct QueryPass {
    app: App,
}

#[tool_router]
impl QueryPass {
    pub fn new(app: App) -> Self {
        Self { app }
    }

    #[tool(description = QUERY, annotations(title = "Read from MySQL", read_only_hint = true))]
    async fn query(
        &self,
        Parameters(arguments): Parameters<QueryArguments>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let call = Call::Query {
            agent: name_of(&context),
            environment: arguments.environment.into(),
            sql: arguments.sql,
        };
        self.forward(call, context).await
    }

    #[tool(description = LIST_TABLES, annotations(title = "List tables", read_only_hint = true))]
    async fn list_tables(
        &self,
        Parameters(arguments): Parameters<ListTablesArguments>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let call = Call::ListTables {
            agent: name_of(&context),
            environment: arguments.environment.into(),
            database: arguments.database,
        };
        self.forward(call, context).await
    }

    #[tool(
        description = DESCRIBE_TABLE,
        annotations(title = "Describe a table", read_only_hint = true)
    )]
    async fn describe_table(
        &self,
        Parameters(arguments): Parameters<DescribeTableArguments>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let call = Call::DescribeTable {
            agent: name_of(&context),
            environment: arguments.environment.into(),
            database: arguments.database,
            table: arguments.table,
        };
        self.forward(call, context).await
    }

    /// Waits for the app, says so from time to time, and takes the question back if the agent
    /// gives up.
    async fn forward(
        &self,
        call: Call,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let progress = context.meta.get_progress_token();
        let mut ticks = interval_at(started + PROGRESS_EVERY, PROGRESS_EVERY);
        let mut answer = std::pin::pin!(self.app.call(call));
        loop {
            tokio::select! {
                biased;
                () = context.ct.cancelled() => {
                    return Err(ErrorData::internal_error("cancelled", None));
                }
                answer = &mut answer => return Ok(result(answer)),
                _ = ticks.tick() => {
                    let Some(token) = progress.clone() else { continue };
                    let passed = started.elapsed().as_secs_f64();
                    let step = ProgressNotificationParam::new(token, passed)
                        .with_message("Waiting for query-pass or for the user");
                    // Without it the agent only waits in silence.
                    let _ = context.peer.notify_progress(step).await;
                }
            }
        }
    }
}

/// A refusal is an answer too: the agent has to read it.
fn result(answer: Result<Answer, crate::app::AppError>) -> CallToolResult {
    let (text, is_refusal) = match answer {
        Ok(answer) => (answer.text, answer.is_refusal),
        Err(error) => (error.to_string(), true),
    };
    let content = vec![ContentBlock::text(text)];
    if is_refusal {
        CallToolResult::error(content)
    } else {
        CallToolResult::success(content)
    }
}

/// Only what the agent says about itself. The app shows it as such.
fn name_of(context: &RequestContext<RoleServer>) -> String {
    let client = context.client_info();
    client.map_or_else(
        || "unnamed".to_owned(),
        |client| format!("{} {}", client.name, client.version),
    )
}

#[tool_handler]
impl ServerHandler for QueryPass {
    fn get_info(&self) -> ServerConfig {
        let own = Implementation::new("query-pass", env!("CARGO_PKG_VERSION"));
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(own)
            .with_instructions(INSTRUCTIONS)
    }
}
