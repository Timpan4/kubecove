# Design System

Start with the [paired component registry](../../scripts/design/registry.json). It lists implementations, consumers and the visual view for each adopted role. The [agent workflow](../../.agents/skills/kubecove-design/SKILL.md) describes how to extend it.

## Reference renders

- [Approved Resources prototype](design/resources-prototype.png) shows the target layout and density. It is a design reference with sample data.
- [Svelte health gallery](design/web.png) and [GPUI health gallery](design/gpui.png) are real Linux captures, cropped to the component area at 2x. Compare each renderer with its own reference. The visual runner writes difference images alongside the paired captures and reports changed pixels. Font rasterization can vary by machine, so inspect the differences before accepting a new reference.

## Component selection

| Role | Svelte | GPUI | Use |
| --- | --- | --- | --- |
| Workflow status | `StatusLabel` | `ui::status_badge` | Use for delivery and operation outcomes. Use the health component for assessed health. |
| Health state | `HealthAssessmentBadge` delegates to `StatusIndicator` | `surface::health_state_badge` delegates to `design::indicator` | Keep source, raw statuses and the focusable tooltip on the assessment wrapper. |
| Partial evidence | `PartialEvidence` | `design::partial` | Independent evidence quality marker. A partial assessment can still be healthy. |
| Restarts | `RestartCount` | `design::restart_count` | Positive counts only. Keep zero neutral and missing values explicitly unavailable. |
| Health filters | `HealthSummaryStrip` | `resources::top_bar` and `health_stat` | Keep Total and the active choice available even at zero. Hide other zero counts. |
| Event row | `EventRow` | `events_tab::event_row` | Exact timestamp on hover, reason, message, source, relative time, scope, type and repeat count above one. |
| Resource facts | `ResourceFact` | `design::fact` | Kind, namespace, readiness and restart facts. Use quiet fills and reserve warning colors for exceptions. |
| Resource identity | `CopyableText` | `table_columns::name_text` | Keep the Pod suffix visible, full name available and copy action separate. |
| Resource table | `ResourceTablePane` | `table::table_panel` | Keep group controls, sort, sticky headings and keyboard selection. |
| Resource toolbar | `ResourceBrowserTopBar` | `resources::top_bar` | Wrap controls at narrow widths. Keep Clear beside Filters. |
| Resource search | `InputGroup` | `inspector::search_input` | Preserve query syntax, errors and keyboard search. |
| Scope dropdown | `ResourceScopeSelector` | `custom_resources::kinds_picker` | Use searchable multi-select with explicit all and empty choices. |
| Scope checkbox | `Checkbox` | `resource_filter_controls::check_box` | Preserve selected scope while narrowing the options. |
| Owner select | `Select` | `resource_filter_controls::gitops_owner_select` | Use the single-owner selection and retain the all-owners choice. |
| Filter presets | `ResourceQueryControls` | `resource_query_controls::query_presets` | Restarts and age presets edit the same query as free text. |
| Ownership map | `ResourceBrowserMapPane` | `map::map_panel` | Keep zoom, selection and live topology together. |
| Map node | `OwnershipResourceNode` | `cards::resource_card` | 326 by 98 logical pixels for connected cards. Preserve kind accents, status stripes and 1.25 line height. |
| Inspector details | `DetailsTab` | `details_tab::details_tab` | Keep the source and evidence beside health and preserve independently expandable sections. |
| Evidence disclosure | `HealthAssessmentBadge` | `status::health_evidence` | Use the same raised surface and keep raw evidence accessible. |
| Health tooltip | `Tooltip` | `table_status::health_badge` | Retain keyboard focus, raw status and the winning sources. |
| Segmented control | `SegmentedControl` | `controls::segment_pill` | Use for exclusive choices such as event type. |
| Saved view dialog | `NamedViewsDialog` | `dialog::named_views_dialog` | Bound width and height, keep focus inside and let Escape cancel editing first. |
| Form field | `Input` | `dialog::input_slot` | Use an accessible name and link validation help. Keep input and submit heights aligned. |
| Action button | `Button` | `controls::button` | Use the existing public variants. Keep destructive confirmation and disabled states. |
| Page frame | `SurfaceFrame` | `surface::frame` | Keep heading, optional actions and delayed feedback in one frame. |
| Loading state | `LoadingState` | `surface::loading` | Delay reveal, reserve space and avoid replacing usable stale data. |
| Empty scope | `ResourceEmpty` | `resources::empty_state` | Explain the missing context or scope and how to continue. |
| Error feedback | `FriendlyError` | `surface::failed` | Keep actionable errors separate from empty results. Preserve permissions and technical details. |

For tables use `ResourceTablePane` and the inspector table with their existing sorting, column widths and virtualization. Use `CopyableText` and `table_columns::name_text` to preserve Pod suffixes. Keep the map's kind icons, ownership edges, status stripes, dotted canvas and selection behavior. Use existing loading delays and stale indicators. An unknown, unloaded or inaccessible resource must never appear healthy.

For forms, dialogs, selectors and buttons use the public Svelte wrappers and the corresponding GPUI Kit controls or existing inspector helpers. Inspect the named views dialog for an example of a scoped form. Keep a single visible keyboard focus target per action, explicit form labels, inline errors and Escape dismissal where safe. Never discard permission checks or confirmations for visual consistency.

## Visual contract

Keep the warm charcoal workspace. Separate neighboring sections with low-contrast rules and spacing. Reserve raised surfaces for menus and dialogs. Keep normal data quiet. A small dot plus readable text carries health. Only warning and degraded states receive a tinted background. The selected resource, the active filter and keyboard focus have separate cues. Do not rely on color alone.

Resource names use 13px type with an 18px line. Status labels use 11px with a 16px line, 2px vertical padding and a 6px dot. The 186px Status column fits Needs attention and Partial with cell padding. Allow larger text and wrapped content to grow. The compact and regular row targets are 36px and 44px. Keep the table horizontally scrollable when columns cannot fit. Never crop glyphs to force a target height.

### Specialized screens

Use `ResourceFact` and `ui::resource_fact` for context, counts and readiness. Use `StatusLabel` and `ui::status_badge` for Helm reconciliation, Argo changes, delivery verdicts and RBAC reviews. Keep independent signals such as sync and health separate. Preserve the full accessible name when a label needs extra context.

Nested evidence, readouts and disclosures share `bg-evidence` and `Tokens::evidence()`. Keep dialog backdrops, terminal colors and syntax highlighting separate. Use the paired caption, label, compact and body tokens for metadata. Check the command palette with both keyboard selection and the preview open.

## Verification

Run `bun run design:check` and `bun run design:gallery` from the repository root. The latter uses the Linux visual drivers to capture the component gallery and registered production screens at 1440 by 900 with 2x scaling. Inspect the paired PNGs under `e2e/artifacts/gpui-visual-*/compare/`. Web is above GPUI. Review the actual pixels, including name suffixes, text baselines, overflow and the distinction between hover, focus and selection. The RMSE score compares renderers and does not approve visual changes.

Run `PARITY_PREFIX=design-system bun run e2e:parity:agent` and the [text fit checks](../../e2e/parity/README.md#equal-tests-rule). Exercise long names, narrow windows, missing metrics, stale data and denied access in the affected feature. Also inspect both default and expanded controls.

The frontend CI gate checks generated tokens, registered implementations and consumers, handbook coverage and paired gallery references. The scanner limits new raw controls, literal colors, selected arbitrary sizes and hard-coded health labels. [Existing exceptions](../../scripts/design/baseline.json) are per file and rule. Remove allowances when migrating code. Counts cannot detect replacements within an existing allowance, behavior or visual quality. Those require review.

## Stack

- Tailwind v4 CSS-first configuration through `@theme inline`.
- bits-ui and hand-authored wrappers in `src/components/ui/svelte/`.
- OKLCH colors. Production starts dark mode in `main-svelte.ts`.
- Inter Variable for body, Geist Variable for headings, Geist Mono Variable for code and metrics.

## Tokens

Edit [paired tokens](../../src/components/design/tokens.json) and run `bun scripts/design/tokens.ts --write`. Commit both generated outputs with the source. Existing semantic surfaces, elevation, fonts and motion remain in `src/App.css`, `rust/gpui/src/theme.rs` and the native motion helpers.

- Color: semantic `--background`, `--foreground`, `--card`, `--primary`, `--muted`, `--destructive`, `--sidebar-*`, `--chart-*`, and `--resource-*` tokens.
- Surface: `--surface-0/1/2/3` for layered depth; use `bg-surface-*` when intent is depth.
- Elevation: `--shadow-*`; use modest shadows for cards and stronger shadows only for floating surfaces.
- Stacking: `--z-*`; do not hardcode `z-50` or `z-40`.
- Radius and type: use defined `rounded-*` and `text-*` scales; use `.tabular-nums` or `font-mono` for metrics.

## Svelte Primitive Rules

- Primitives use `cn()` from `@/lib/utils` and `data-slot`.
- Buttons default compact. Keep density unless interaction needs more space.
- Use `Card` elevation: `flat` for forms, `raised` for hoverable lists, `overlay` for floating surfaces.
- Preserve visible keyboard focus and `aria-invalid` styles.

## Motion and Platforms

Use finite transitions. Infinite animation in transformed or scaled containers can rasterize blank in WebKit; existing infinite effects remain outside transformed subtrees and respect `prefers-reduced-motion`.

Check shadow and blur changes on WebKit and WebKitGTK as well as WebView2. Call out transformed elevation or blur in PR.
