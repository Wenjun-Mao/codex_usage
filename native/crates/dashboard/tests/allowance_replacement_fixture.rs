//! Run the account test inputs through the production query and renderer.
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use usage_account::{self as account, Account};
use usage_query::Selection;

#[path = "../../account/test-support/allowance.rs"]
mod input;
pub use input::*;

pub struct Output {
    pub report: Value,
    pub page: Value,
    pub html: String,
    pub raw: Vec<Value>,
}

impl Output {
    pub fn rates(&self) -> &[Value] {
        let rates = self.report["paces"][0].as_array().unwrap();
        assert_eq!(rates.len(), 3);
        rates
    }

    pub fn periods(&self) -> &[Value] {
        self.page["reset_history"]["periods"].as_array().unwrap()
    }
}

impl Case {
    pub fn visit<T>(
        &self,
        check: impl FnOnce(&mut Account<'_>, &Selection, &Connection) -> Result<T>,
    ) -> Result<T> {
        self.with_account(|account, now, read| {
            let selection = Selection::parse(
                &Default::default(),
                &json!({"timezone": self.timezone}),
                now,
            )?;
            check(account, &selection, read)
        })
    }

    pub fn run(&self) -> Result<Output> {
        self.visit(|account, selection, _| {
            let report = account.report().clone();
            let raw = account
                .points(0., f64::INFINITY)
                .map(|p| p.exported())
                .collect();
            let mut page = account.history(&json!({"kind":"","index":-1,"capture_page":0,
                "capture_order":"newest","uncertain_page":0}))?;
            // Request actual member IDs; the overview emits only counts.
            for (i, period) in page["reset_history"]["periods"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .enumerate()
            {
                let detail = account
                    .history(&json!({"kind":"periods","index":i,"capture_page":0,
                    "capture_order":"newest","uncertain_page":0}))?;
                *period = detail["reset_history"]["periods"][i].clone();
            }
            let (html, _) =
                usage_dashboard::render_allowance(account, selection, "synthetic", None, "eager")?;
            assert_eq!(account.report(), &report);
            Ok(Output {
                report,
                page,
                html,
                raw,
            })
        })
    }
}
