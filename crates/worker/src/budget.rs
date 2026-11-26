use news_core::cost::{by_day, month_spent, month_total, paused, projection, DayCost, Prices, STRONG_STAGES};
use worker::{D1Database, Result};

use crate::db;

const WINDOW_DAYS: i64 = 8;

pub struct Report {
    pub days: Vec<DayCost>,
    pub month_total: f64,
    pub strong_spent: f64,
    pub strong_budget: f64,
    pub projected: Option<f64>,
    pub min_days: usize,
    pub budget_monthly: f64,
    pub paused: bool,
    pub prices: Prices,
}

impl Report {
    pub fn warning(&self) -> Option<String> {
        if self.paused {
            Some(format!(
                "summaries, translations and alert checks are paused: ${:.2} of the ${:.2} monthly model budget is used",
                self.strong_spent, self.strong_budget
            ))
        } else {
            self.projected
                .filter(|p| *p > self.budget_monthly)
                .map(|p| format!("this month is on track for about ${p:.2}, over the ${:.2} budget", self.budget_monthly))
        }
    }
}

pub async fn report(db: &D1Database) -> Result<Report> {
    let prices: Prices = db::setting(db, "model_prices").await?;
    let plan: f64 = db::setting(db, "plan_monthly").await?;
    let budget_monthly: f64 = db::setting(db, "budget_monthly").await?;
    let strong_budget: f64 = db::setting(db, "strong_model_budget").await?;
    let free_daily: f64 = db::setting(db, "workers_ai_free_daily").await?;
    let min_days: usize = db::setting(db, "projection_min_days").await?;
    let (today, usage) = db::usage_since(db, WINDOW_DAYS).await?;
    let month = today.get(..7).unwrap_or("");
    let days = by_day(&usage, &prices, free_daily);
    let strong_spent = month_spent(&usage, &prices, month, Some(&STRONG_STAGES));
    Ok(Report {
        month_total: month_total(&days, month),
        projected: projection(&days, &today, plan, min_days),
        min_days,
        paused: paused(strong_spent, strong_budget),
        days,
        strong_spent,
        strong_budget,
        budget_monthly,
        prices,
    })
}

pub async fn strong_paused(db: &D1Database) -> Result<bool> {
    report(db).await.map(|r| r.paused)
}
