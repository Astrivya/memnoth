/// Search words for one catalog entry.
///
/// Per-entry, not one shared alias list: a word every row matches is not a
/// filter. The list stays small and task-shaped on purpose.
fn catalog_keywords(name: &str) -> &'static [&'static str] {
    match name {
        "Context7" => &["docs", "documentation", "library", "version"],
        "GitHub" => &["repo", "repository", "issues", "pull", "actions"],
        "Playwright" => &["browser", "testing", "automation", "accessibility"],
        "Chrome DevTools" => &["browser", "debug", "profile", "devtools"],
        "Serena" => &["code", "symbol", "semantic", "edit"],
        "Linear" => &["issues", "project", "cycle", "work"],
        "Notion" => &["pages", "database", "workspace", "docs"],
        "Figma" => &["design", "component", "variable"],
        "Sentry" => &["errors", "traces", "monitoring", "triage"],
        "Grafana" => &["dashboards", "metrics", "logs", "alerts"],
        "Supabase" => &["postgres", "database", "auth", "storage"],
        "Exa" => &["search", "web", "crawl"],
        "Firecrawl" => &["search", "scrape", "crawl", "web"],
        "Vercel" => &["deploy", "hosting", "logs", "projects"],
        "Neon" => &["postgres", "database", "branch", "serverless"],
        "Stripe" => &["payments", "billing", "customers", "checkout"],
        _ => &[],
    }
}
