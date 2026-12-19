# Rule: auto-commit at the end of every agent chat

When a coding-agent session is finished (the user's request is answered or the last edit is complete), do not stop with uncommitted changes and wait for a manual commit request. Stage and commit the session's work automatically before ending the chat.

## Do

- Inspect `git status` and `git diff` (including untracked files) before committing, and make sure the changes belong to the task or earlier work from the same session.
- Run the checks that apply to the change first — see [`workflows/verify.md`](../workflows/verify.md) and [`workflows/finish-session.md`](../workflows/finish-session.md) — and state exactly what ran in the final reply.
- Keep commits focused and use Conventional Commits with scopes (`docs(agent):`, `feat(host):`, `fix(android):`, etc.), as described in [`CONTRIBUTING.md`](../../CONTRIBUTING.md).
- Commit the session's changes on the current branch; split logically separate work into separate commits.
- Leave a clean working tree (no unstaged or untracked task files) and report the commit hash(es) in the final answer.
- If the user explicitly asks for changes to be left uncommitted, honour that request and say so.

## Do not

- Commit or stage secrets or personal data: passcodes, real device UIDs or names, LAN IP addresses, raw camera/audio dumps, `.pcap`/`.bin` captures, or anything under `tools/fixtures/raw/` and `tools/fixtures/personal/` (both gitignored).
- Commit build artefacts, generated caches, or unrelated dirty files that did not come from the session. Exclude them and mention the leftovers instead of hiding them.
- Skip verification to force a commit. If a check fails and cannot be fixed in scope, do not claim it passed — report the failure and only commit if the change is safe and intentional.
- Push, rewrite history, amend commits or force-push unless the user asks. Auto-commit is a local `git commit`, not a `git push`.
- Use `--no-verify` or otherwise bypass hooks to hide failures.

## What if there is nothing to commit?

If the working tree is already clean (for example a read-only answer or a no-op request), say that there is nothing to commit and end the chat normally.

## Flow

The procedure and diagram live in [`workflows/finish-session.md`](../workflows/finish-session.md).
