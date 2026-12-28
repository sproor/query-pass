use crate::{
    activity::{AgentId, EntryId},
    statement::{Approval, ApprovalRequest},
};

/// Asks the user whether an agent's statement may run on a production server.
pub trait ApprovalDesk {
    /// Waits for the answer, for 2 minutes at most. Dropping the future takes the question back.
    /// An agent with a permit gets its answer at once, and the user sees nothing.
    fn ask(
        &self,
        entry: EntryId,
        question: &ApprovalQuestion,
    ) -> impl Future<Output = Approval> + Send;
}

#[derive(Debug, Clone)]
pub struct ApprovalQuestion {
    /// What the agent calls itself.
    pub agent: String,
    pub agent_id: AgentId,
    pub request: ApprovalRequest,
    /// Masking is switched off, so the agent would see real values.
    pub is_unmasked: bool,
    /// The statement uses a column that masking hides.
    pub touches_masked: bool,
}
