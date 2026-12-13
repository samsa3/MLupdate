//! Pipeline orchestration: collect → candidates → shortlist → score →
//! explain → compile → mark briefed. The local-only guarantee lives here:
//! every model stage has a deterministic fallback, so a briefing is always
//! produced even with Ollama down.

use std::path::Path;

use anyhow::{Context, Result};
use chrono::Utc;

use crate::collect::{self, CollectReport};
use crate::compile;
use crate::config::Config;
use crate::explain::{self, ExplainOutcome};
use crate::filter;
use crate::ollama::{Model, OllamaClient};
use crate::scorer::{self, ScoreOutcome};
use crate::sources;
use crate::store;

#[derive(Debug)]
pub struct BuildReport {
    pub date: String,
    pub collected: CollectReport,
    pub candidates: usize,
    pub shortlisted: usize,
    pub kept: usize,
    /// How many shortlisted items the model actually scored (rest fell back).
    pub scoring_model_items: usize,
    pub explained_with_model: usize,
    pub briefing_path: String,
}

/// Plain-text report mirroring `collect::render_report`, plus the pipeline
/// tallies and the briefing location.
pub fn render_build_report(report: &BuildReport) -> String {
    let mut out = format!("date: {}\n", report.date);
    out.push_str(&collect::render_report(&report.collected));
    out.push_str(&format!(
        "candidates {}, shortlisted {}, kept {}\n",
        report.candidates, report.shortlisted, report.kept
    ));
    out.push_str(&format!(
        "model scoring: {}/{} items\n",
        report.scoring_model_items, report.shortlisted
    ));
    out.push_str(&format!(
        "explanations: {}/{} via model\n",
        report.explained_with_model, report.kept
    ));
    out.push_str(&format!("briefing: {}\n", report.briefing_path));
    out
}

/// `None` → today (UTC). `Some(s)` → must parse as `%Y-%m-%d`, returned
/// canonically; anything else is an error naming the bad value.
pub fn resolve_date(input: Option<&str>) -> Result<String> {
    match input {
        None => Ok(Utc::now().format("%Y-%m-%d").to_string()),
        Some(s) => chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .map(|d| d.format("%Y-%m-%d").to_string())
            .with_context(|| format!("invalid date '{s}' (expected YYYY-MM-DD)")),
    }
}

/// Run the full pipeline with injected sources and model.
pub async fn build_with(
    sources: Vec<Box<dyn crate::types::Source>>,
    model: &dyn Model,
    cfg: &Config,
    date: &str,
    force: bool,
) -> Result<BuildReport> {
    // 1. collect (per-source failures tolerated, as in M1)
    let collected = collect::collect_with(sources, cfg).await?;

    // 2. open the store; --force clears that date's briefed marks
    let db_path = Path::new(&cfg.pipeline.data_dir).join("ai-briefing.db");
    let conn = store::open(&db_path)?;
    if force {
        store::clear_briefed(&conn, date)?;
    }

    // 3-4. fresh candidates → keyword shortlist
    let candidates = store::list_candidates(&conn, cfg.pipeline.recency_window_hours as i64)?;
    let candidates_count = candidates.len();
    let short = filter::shortlist(&candidates, filter::MAX_SCORER_CANDIDATES);
    let shortlisted = short.len();

    // 5. nothing fresh: write an empty briefing — but never clobber one that
    //    already exists for this date (a re-run must not erase the day's work)
    if short.is_empty() {
        let briefing_file = compile::briefing_path(&cfg.pipeline.data_dir, date);
        if !briefing_file.exists() {
            let md = compile::render_briefing(date, &[]);
            compile::write_briefing(&cfg.pipeline.data_dir, date, &md)?;
        }
        return Ok(BuildReport {
            date: date.to_string(),
            collected,
            candidates: candidates_count,
            shortlisted,
            kept: 0,
            scoring_model_items: 0,
            explained_with_model: 0,
            briefing_path: briefing_file.to_string_lossy().into_owned(),
        });
    }

    // 6. score — gate on availability so a downed Ollama costs zero calls
    let model_available = model.available().await;
    let scoring = if model_available {
        scorer::score_candidates(model, &short).await
    } else {
        ScoreOutcome {
            items: scorer::fallback_scores(&short),
            model_scored: 0,
        }
    };
    let kept_count = cfg.pipeline.items_per_day.min(scoring.items.len());
    let kept = &scoring.items[..kept_count];

    // 7. explain sequentially (one small CPU model at a time)
    let mut briefing_items = Vec::with_capacity(kept.len());
    let mut explained_with_model = 0;
    for scored in kept {
        let outcome = if model_available {
            explain::explain_item(model, &scored.item).await
        } else {
            ExplainOutcome {
                text: explain::fallback_explanation(&scored.item),
                used_model: false,
            }
        };
        if outcome.used_model {
            explained_with_model += 1;
        }
        briefing_items.push(compile::BriefingItem {
            scored: scored.clone(),
            explanation: outcome.text,
        });
    }

    // 8. compile + write
    let md = compile::render_briefing(date, &briefing_items);
    let path = compile::write_briefing(&cfg.pipeline.data_dir, date, &md)?;

    // 9. mark the kept items as briefed on this date
    let urls: Vec<String> = briefing_items
        .iter()
        .map(|b| b.scored.item.url.clone())
        .collect();
    store::mark_briefed(&conn, &urls, date)?;

    Ok(BuildReport {
        date: date.to_string(),
        collected,
        candidates: candidates_count,
        shortlisted,
        kept: kept_count,
        scoring_model_items: scoring.model_scored,
        explained_with_model,
        briefing_path: path.to_string_lossy().into_owned(),
    })
}

/// Convenience: config-driven sources + local Ollama client. Stored provider
/// keys (data/keys.toml) decide which optional sources join the fetch.
pub async fn build(cfg: &Config, date: Option<&str>, force: bool) -> Result<BuildReport> {
    let date = resolve_date(date)?;
    let keys = sources::load_keys(&sources::keys_path(&cfg.pipeline.data_dir));
    let sources = collect::build_sources(cfg, &keys);
    let model = OllamaClient::new(cfg.model.ollama_url.clone(), cfg.model.name.clone());
    build_with(sources, &model, cfg, &date, force).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{DeadModel, ScriptedModel};
    use crate::types::{Kind, RawItem, Source};
    use chrono::Utc;

    fn raw_item(
        url: &str,
        title: &str,
        summary: Option<&str>,
        published_at: chrono::DateTime<Utc>,
    ) -> RawItem {
        RawItem {
            url: url.into(),
            title: title.into(),
            source: "mock".into(),
            kind: Kind::News,
            published_at: Some(published_at),
            summary: summary.map(String::from),
        }
    }

    struct MockSource {
        name: String,
        items: Vec<RawItem>,
    }

    #[async_trait::async_trait]
    impl Source for MockSource {
        fn name(&self) -> String {
            self.name.clone()
        }
        async fn fetch(&self) -> anyhow::Result<Vec<RawItem>> {
            Ok(self.items.clone())
        }
    }

    /// Two fresh, AI-relevant items (keyword "LLM" in both titles).
    /// Staggered timestamps make the store's published_at ordering
    /// deterministic: item one (newer) is candidate id 1.
    fn mock_sources() -> Vec<Box<dyn Source>> {
        let now = Utc::now();
        vec![Box::new(MockSource {
            name: "mock".into(),
            items: vec![
                raw_item(
                    "https://x/1",
                    "LLM release one",
                    Some("A new language model was released today."),
                    now,
                ),
                raw_item(
                    "https://x/2",
                    "LLM release two",
                    None,
                    now - chrono::Duration::hours(1),
                ),
            ],
        })]
    }

    fn temp_cfg(name: &str) -> Config {
        let dir = std::env::temp_dir().join(format!("ai-briefing-build-test-{name}"));
        std::fs::remove_dir_all(&dir).ok(); // fresh state
        let mut cfg = Config::default();
        cfg.pipeline.data_dir = dir.to_string_lossy().into_owned();
        cfg
    }

    #[tokio::test]
    async fn test_build_without_model_still_writes_briefing() {
        let cfg = temp_cfg("dead-model");
        let dead = DeadModel::default();
        let report = build_with(mock_sources(), &dead, &cfg, "2026-12-12", false)
            .await
            .unwrap();
        assert_eq!(report.candidates, 2);
        assert_eq!(report.shortlisted, 2);
        assert_eq!(report.kept, 2);
        assert_eq!(report.scoring_model_items, 0);
        assert_eq!(report.explained_with_model, 0);
        // the availability gate must cost ZERO model calls when down
        assert_eq!(dead.call_count(), 0);
        let md = std::fs::read_to_string(&report.briefing_path).unwrap();
        assert!(md.contains("LLM release one"));
        assert!(md.contains("LLM release two"));
        // fallback explanations: summary text for item 1, title+source for item 2
        assert!(md.contains("A new language model was released today."));
        assert!(md.contains("LLM release two — from mock."));
        std::fs::remove_dir_all(&cfg.pipeline.data_dir).ok();
    }

    #[tokio::test]
    async fn test_build_with_scripted_model_scores_and_explains() {
        let cfg = temp_cfg("scripted");
        // Per-item scoring in candidate order (published_at DESC): item one
        // scores 6, item two scores 9. Explanations then run score-DESC:
        // item two first, item one second.
        let model = ScriptedModel::ok(vec![
            r#"{"score":6,"category":"news"}"#,
            r#"{"score":9,"category":"news"}"#,
            r#"{"text":"Explained two."}"#,
            r#"{"text":"Explained one."}"#,
        ]);
        let report = build_with(mock_sources(), &model, &cfg, "2026-12-12", false)
            .await
            .unwrap();
        assert_eq!(report.scoring_model_items, 2);
        assert_eq!(report.explained_with_model, 2);
        assert_eq!(report.kept, 2);
        assert_eq!(model.call_count(), 4); // 2 scorings + 2 explanations
        let md = std::fs::read_to_string(&report.briefing_path).unwrap();
        assert!(md.contains("Explained two."));
        assert!(md.contains("Explained one."));
        assert!(md.contains("> **Top story:** LLM release two"));
        std::fs::remove_dir_all(&cfg.pipeline.data_dir).ok();
    }

    #[tokio::test]
    async fn test_second_build_skips_briefed_items() {
        let cfg = temp_cfg("second-run");
        let first = build_with(
            mock_sources(),
            &DeadModel::default(),
            &cfg,
            "2026-12-12",
            false,
        )
        .await
        .unwrap();
        assert_eq!(first.kept, 2);
        let first_md = std::fs::read_to_string(&first.briefing_path).unwrap();
        let second = build_with(
            mock_sources(),
            &DeadModel::default(),
            &cfg,
            "2026-12-12",
            false,
        )
        .await
        .unwrap();
        assert_eq!(second.candidates, 0);
        assert_eq!(second.kept, 0);
        // the existing briefing must not be clobbered by the empty re-run
        assert_eq!(
            std::fs::read_to_string(&second.briefing_path).unwrap(),
            first_md
        );
        std::fs::remove_dir_all(&cfg.pipeline.data_dir).ok();
    }

    #[tokio::test]
    async fn test_force_reincludes_briefed_items_for_that_date() {
        let cfg = temp_cfg("force");
        let first = build_with(
            mock_sources(),
            &DeadModel::default(),
            &cfg,
            "2026-12-12",
            false,
        )
        .await
        .unwrap();
        assert_eq!(first.kept, 2);
        let forced = build_with(
            mock_sources(),
            &DeadModel::default(),
            &cfg,
            "2026-12-12",
            true,
        )
        .await
        .unwrap();
        assert_eq!(forced.candidates, 2);
        assert_eq!(forced.kept, 2);
        std::fs::remove_dir_all(&cfg.pipeline.data_dir).ok();
    }

    #[tokio::test]
    async fn test_build_with_no_candidates_writes_empty_briefing() {
        let cfg = temp_cfg("no-candidates");
        let report = build_with(vec![], &DeadModel::default(), &cfg, "2026-12-12", false)
            .await
            .unwrap();
        assert_eq!(report.kept, 0);
        assert_eq!(report.scoring_model_items, 0);
        let md = std::fs::read_to_string(&report.briefing_path).unwrap();
        assert!(md.contains("_Nothing fresh today._"));
        std::fs::remove_dir_all(&cfg.pipeline.data_dir).ok();
    }

    #[test]
    fn test_resolve_date_rejects_invalid() {
        assert_eq!(resolve_date(Some("2026-12-12")).unwrap(), "2026-12-12");
        assert!(resolve_date(Some("2026-13-45")).is_err());
        assert!(resolve_date(Some("yesterday")).is_err());
        let today = Utc::now().format("%Y-%m-%d").to_string();
        assert_eq!(resolve_date(None).unwrap(), today);
    }
}
