import { useArticleSuggestions } from "./use-article-suggestions"

function dateLabel(value: string) {
  return new Date(value).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    year: "numeric",
  })
}

export function WhatsNew() {
  const report = useArticleSuggestions()
  const items = report?.items ?? []
  return (
    <>
      <section className="whats-new" aria-labelledby="whats-new-title" aria-busy={!report}>
        <div className="section-label">
          <h2 id="whats-new-title">Recent Articles</h2>
        </div>
        {!report ? (
          <p className="discovery-empty">Loading articles…</p>
        ) : items.length ? (
          <ul className="discovery-list">
            {items.map((item) => {
              const published =
                item.published_at && Number.isFinite(Date.parse(item.published_at))
                  ? item.published_at
                  : null
              const date = published ?? item.shared_at
              return (
                <li key={item.id ?? item.hn_id}>
                  <a
                    className="discovery-source"
                    href={item.article_url}
                    target="_blank"
                    rel="noopener noreferrer"
                  >
                    {item.title}
                    <span className="sr-only"> (opens in a new tab)</span>
                  </a>
                  <div className="discovery-meta">
                    <span>
                      {item.source_name ?? "Hacker News"} ·{" "}
                      {published
                        ? "Published"
                        : item.provider && item.provider !== "hacker_news"
                          ? "Added"
                          : "Shared on HN"}{" "}
                      <time dateTime={date}>{dateLabel(date)}</time>
                    </span>
                  </div>
                </li>
              )
            })}
          </ul>
        ) : (
          <p className="discovery-empty">
            {report.status === "disabled"
              ? "Article suggestions are turned off."
              : report.status === "unavailable"
                ? "Unavailable right now."
                : "No saved articles available yet."}
          </p>
        )}
      </section>
    </>
  )
}
