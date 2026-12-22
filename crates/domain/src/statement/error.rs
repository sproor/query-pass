/// Why a statement is not a read that an agent may run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StatementError {
    #[error("there is no statement")]
    Empty,
    #[error("the statement is too long")]
    TooLong,
    #[error("the statement cannot be read: {0}")]
    Unreadable(String),
    #[error("the statement could not be analysed")]
    Internal,
    #[error("only one statement can run at a time")]
    SeveralStatements,
    #[error("every statement has its own connection and commits by itself, so this has no effect")]
    SessionStatement,
    #[error("only SELECT and plain EXPLAIN are allowed")]
    NotARead,
    #[error("comments are not allowed")]
    Comment,
    #[error("executable comments (/*! ... */) are not allowed")]
    ExecutableComment,
    #[error("optimizer hints (/*+ ... */) are not allowed")]
    OptimizerHint,
    #[error("the character {0:?} is not allowed outside a string")]
    Character(char),
    #[error("`{0}` is not allowed here")]
    Token(String),
    #[error("system variables are not allowed: {0}")]
    SystemVariable(String),
    #[error("user variables are not allowed: {0}")]
    UserVariable(String),
    #[error("the system database {0} is not available")]
    SystemDatabase(String),
    #[error("the function {0} is not on the list of allowed functions")]
    UnknownFunction(String),
    #[error("write the function {0} without quotes and without a space before the parenthesis")]
    FunctionSpelling(String),
    #[error("the name {0} differs only in case from a WITH name")]
    AmbiguousName(String),
    #[error("INTO is not allowed")]
    Into,
    #[error("locking reads are not allowed")]
    Lock,
    #[error("SELECT modifiers other than DISTINCT are not allowed")]
    Modifier,
    #[error("only EXPLAIN without options is allowed")]
    ExplainOption,
    #[error("{0} is not supported")]
    Unsupported(&'static str),
}

/// What the finding means when the user runs the statement by hand. Ordered by weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Effect {
    /// Refused for agents only.
    Harmless,
    /// Probably a read, but nothing proves it.
    Unproven,
    /// Must be treated as a change.
    Change,
}

impl StatementError {
    pub fn effect(&self) -> Effect {
        match self {
            Self::Comment
            | Self::SystemVariable(_)
            | Self::SystemDatabase(_)
            | Self::Modifier
            | Self::AmbiguousName(_) => Effect::Harmless,
            Self::OptimizerHint
            | Self::UserVariable(_)
            | Self::UnknownFunction(_)
            | Self::FunctionSpelling(_) => Effect::Unproven,
            Self::Empty
            | Self::TooLong
            | Self::Unreadable(_)
            | Self::Internal
            | Self::SeveralStatements
            | Self::SessionStatement
            | Self::NotARead
            | Self::ExecutableComment
            | Self::Character(_)
            | Self::Token(_)
            | Self::Into
            | Self::Lock
            | Self::ExplainOption
            | Self::Unsupported(_) => Effect::Change,
        }
    }
}
