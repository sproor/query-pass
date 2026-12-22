//! Rows that the window has loaded. They stay here in full, and the window gets short texts.

use std::sync::Arc;

use query_pass_domain::{
    ports::{Answer, Page},
    result::{ResultColumn, Row},
};

/// The loaded rows of one result. Copies share the rows.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    pub columns: Arc<[ResultColumn]>,
    pages: Vec<Arc<Vec<Row>>>,
}

impl Loaded {
    pub fn new(columns: Vec<ResultColumn>, rows: Vec<Row>) -> Self {
        Self {
            columns: columns.into(),
            pages: vec![Arc::new(rows)],
        }
    }

    pub(super) fn from_answer(answer: &Answer) -> Option<Self> {
        match answer {
            Answer::Rows { columns, page, .. } => {
                Some(Self::new(columns.clone(), page.rows.clone()))
            }
            Answer::Done { .. } => None,
        }
    }

    pub(super) fn add(&mut self, page: &Page) {
        self.pages.push(Arc::new(page.rows.clone()));
    }

    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.pages.iter().flat_map(|page| page.iter())
    }
}
