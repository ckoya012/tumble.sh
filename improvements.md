# Improvements

Prioritized product and production-readiness backlog. Work through small, independently verified changes. For complex features, write an ExecPlan (`.agent/PLANS.md`).

## Agreed order

1. Secure local configuration and focus on latency
2. Strengthen production operations, frontend usability, grounded-answer quality
3. Implement deeper learning features later (quizzes, summaries, sketchboard)
4. Implement accounts last

## Immediate priorities

### Security

- [ ] Rotate potentially exposed credentials through their issuers
- [ ] Coordinate collaborator re-clones after history rewrite
- [ ] Restrict SSH: set `sshAllowedIps` in `infra/pulumi/Pulumi.tumble.sh.yaml` (it defaults to `0.0.0.0/0`, so port 22 is open to the internet) or move to Tailscale. Confirm password login is disabled on the VM
- [ ] Fix rate-limit client IP: `create_exploration` (`apps/api/src/exploration_routes.rs`) keys limits on the TCP peer, which is always a Cloudflare edge. Read `CF-Connecting-IP` (safe because the firewall only admits Cloudflare) so per-visitor limits work and one client cannot exhaust `MAX_GLOBAL_CREATIONS_PER_MINUTE` for everyone
- [ ] Cap AI spend: generation is limited per chat (`generation:{id}`), so many new chats bypass it. Add a per-client generation limit and set a spending cap in OpenRouter
- [ ] Reduce prompt-injection impact: Hacker News sources can carry hidden instructions. The model has no tools and sees only its own chat, so the risk is misleading answers or phishing links; show link domains clearly in answers
- [ ] Harden the VM: enable unattended security upgrades, set up database backups, and keep `/opt/tumble/.env` readable only by root
- [ ] Tell users that chats are stored on the server and that owner tokens live in browser `localStorage` (anyone with the device can open those chats)

### Latency

- [ ] Investigate summary-generation latency with phase instrumentation
- [ ] Measure deployed General/HN roots and grounded follow-ups
- [ ] Persist complete provider/model/prompt provenance for investigations

### Production safety

- [ ] Add per-user/anonymous daily limits and global spending circuit breaker
- [ ] Configure HTTPS, edge limits, private PostgreSQL networking
- [ ] Define trusted-proxy behavior and edge client limits
- [ ] Configure external alert destination and independent host heartbeat
- [ ] Push images to ECR only after CI passes: give `build-and-push` in `.github/workflows/deploy-image.yml` `needs: checks`. Today it runs in parallel with the checks, so a failing `main` commit still pushes its images and moves `latest`, and failed builds count toward the keep-last-5 rollback images. Deferred to keep deploys fast. Until then, deploy by commit hash (`just deploy <sha>`), not `latest`.
- [ ] Exercise graceful shutdown, rolling deployment, dependency outages
- [ ] Confirm the first production `hn-hourly` run logs `embeddings Sync` and publishes new stories in the same run
- [ ] Drop the unused `exploration_attachments` table. Reference-file upload was removed from the app, but the table (created in `apps/api/migrations/0001_current_schema.sql`) still holds the extracted text of earlier uploads, and nothing reads or writes it. Decide whether to keep or export that data, then add an incremental migration (`DROP TABLE exploration_attachments;`)

## Frontend experience

- [ ] Revisit KB empty-state placeholder ("None selected" is provisional)
- [ ] Add Continue learning: restore saved location, expose unresolved questions
- [ ] Add bookmarks and learner-authored notes
- [ ] Export selected answers/notes to Markdown with attribution
- [ ] Provide lightweight first-session example
- [ ] Capture answer-version-specific feedback
- [ ] Test on real phones, not just browser viewports

## Grounding and content quality

- [ ] Expand foundational learning coverage with authoritative sources
- [ ] Implement date-aware retrieval for explicit news/recent questions
- [ ] Evaluate bounded semantic recovery on real multi-KB queries
- [ ] Create larger real-corpus evaluation covering retrieval and explanations
- [ ] Assess semantic claim support through reviewed examples
- [ ] Repair malformed Markdown tables in answers. Example (local chat "what's loopforge?"): the model wrote a two-column header but one cell per row, separating the term from its description with a dash instead of `|`:

      | Feature | Description |
      |---------|-------------|
      | **Template‑driven generation** – uses a set of built‑in or user‑provided Jinja‑style templates. |

  Every row renders under "Feature" and the Description column is empty; the squeezed header also breaks mid-word ("Descriptio / n"). Options: an answer-prompt rule that each row has one cell per header column; a render-time repair (like `quoteMermaidLabels` in `features/answers/mermaid-source.ts`) that splits rows only when every row is short of cells and reads `**term** – text`; and table headers that wrap on whole words only.

## Deeper learning features (later)

- [ ] Optional learning goal, experience level, session depth
- [ ] Contextual next actions: simplify, worked example, comparison
- [ ] Curated paths and prerequisite guidance
- [ ] Saved concepts and spaced review
- [ ] Measure learning outcomes and return-to-learning behavior

## Accounts (last)

- [ ] Optional recoverable sign-in with anonymous starts
- [ ] Safely claim/migrate anonymous explorations
- [ ] Cross-device continuity and account recovery
- [ ] Account export/deletion

## Not a priority

Graph database, microservice rewrite, decorative animation, voice, autonomous agents, many integrations, click-based mastery dashboards.

## Deferred technical work

### Ingestion

- [ ] Execute HN entry-point retirement regressions after authorization
- [ ] Benchmark realistic corpus throughput before scale-out
- [ ] Add durable automatic thread takedowns

### Search

- [ ] Complete configured search feature parity (keyword ranking, homepage discovery)
- [ ] Design production-search evaluator with approved query accounting

### Validation

- [ ] Execute repository cleanup regressions with authorization
- [ ] Execute importer-retirement regressions on disposable PostgreSQL
