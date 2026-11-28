# Training the FlashPilot AI (local assistant knowledge)

FlashPilot's AI — the **Advisor** (cloud, streamed) and the **local FlashPilot
Assistant** (offline, text-grounded) — is only as good as the knowledge it is
grounded on. This page is the contributor guide for adding, correcting and
extending that knowledge.

## Where the knowledge lives

| Knowledge kind | Source of truth | Notes |
|---|---|---|
| Flashing flows | `src/flows.rs` (`flow!` macro) | The Rust registry is the source of truth; the Python shim and GUI mirror it. Retrieval turns these lines into chunks (`retrieval._flows_to_chunks`). |
| Operation / failure notes | `operations/**/*.md` | BM25-lite corpus root #1 for the local assistant (`retrieval.candidate_roots`). One folder per job (`frp/`, `flashing/`, `battery/`, …), brand/model subfolders where needed. |
| Product / design docs | `docs/**/*.md` | Corpus root #2 for the local assistant. |
| Failure causes | `python/core/ai/errors.py` (`CAUSES`) | Pattern → why → fix → risk catalogue the advisor uses for log-tail grounding. |

The local assistant builds a combined index over the candidate roots plus the
flow registry (`retrieval.build_combined(roots, flows_path)`).

## How to add knowledge

1. **New flow** — add it in `src/flows.rs` with the `flow!` macro. The GUI picks
   it up via `flashpilot-bridge flow-list`; docs and retrieval follow from there.
2. **New operation note** — write a concise Markdown note under `operations/`.
   Ground every claim in a real flow key / partition / command; never invent
   commands FlashPilot does not ship.
3. **New failure mode** — add a `Cause` entry in `python/core/ai/errors.py` with:
   - `pattern` — regex over real bridge / ADB / libusb output,
   - `why` — mechanism,
   - `fix` — ordered, concrete steps,
   - `risk` — what can go wrong / whether a backup is required.
4. **New device / chipset knowledge** — operation notes per brand/model; keep
   VID/PID, PID-stage and engine mapping truthful.

## How to refresh the local index

```python
from python.core.ai import retrieval

retrieval.reset_default_index()          # drop the cached index
retrieval.default_index()               # rebuild over candidate roots + flows.rs
```

The index is cached per process; restart the app (or call `reset_default_index`)
after changing the corpus.

## Roadmap for the AI itself

- Move beyond keyword retrieval for open-ended debugging questions; fine-tune
  / distill over the accumulated corpus and real log fixtures.
- Keep the **read-only** contract: training data and answers must never include
  IMEI alteration, Knox bypass steps, or instructions for devices the user does
  not own — those stay gated/experimental and manual-only.

## Contributing checklist for AI changes

- [ ] New knowledge is grounded in shipped flows/commands/partitions.
- [ ] Failure-cause patterns are regexes over *real* emitted strings.
- [ ] No secrets, serials, IMEIs, tokens or activation-gated content in the corpus.
- [ ] Local-assistant tests pass (`tests/test_ai_*.py`).
- [ ] `docs/ai-advisor.md` updated when behaviour changes.
