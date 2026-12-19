# Workflow: finish a session and auto-commit

Every agent session ends with the work committed locally. This is mandatory for coding agents (see [`rules/auto-commit.md`](../rules/auto-commit.md)); it is not a wait-for-the-user manual step.

## Flow

```mermaid
flowchart TD
    A["Finish edits and prepare the answer"] --> B["Run checks for touched areas (verify workflow)"]
    B --> C["git status and git diff: inspect session changes"]
    C --> D{"Changes to commit?"}
    D -->|no| E["Report clean tree / nothing to commit"]
    D -->|yes| F{"Secrets, personal captures or build artefacts present?"}
    F -->|yes| G["Exclude them from staging and keep them out of history"]
    G --> H
    F -->|no| H["Stage only the session's changes"]
    H --> I["git commit with Conventional Commit message(s)"]
    I --> J["Confirm git status is clean and report commit hash(es)"]
    E --> K["End chat"]
    J --> K
```

## Steps

1. **Finish the task.** Make the last edit, update any docs the change requires, and prepare the answer you are going to give the user.
2. **Verify.** Run the strongest checks that apply to the touched areas from [`verify.md`](verify.md), and record the exact commands and results. Do not claim checks you did not run.
3. **Inspect.** Run `git status --short` and `git diff` (plus a review of untracked files) so no unrelated dirty file, secret or build output slips in.
4. **Stage and commit.**

   ```powershell
   git add <explicit paths or the relevant folders>
   git commit -m "docs(agent): ..."
   ```

   Use Conventional Commits with a scope (see [`CONTRIBUTING.md`](../../CONTRIBUTING.md)); split logically unrelated work into separate commits.
5. **Confirm.** Run `git status` again; the working tree should be clean except for deliberately excluded files. Report the commit hash(es) and verification in the final reply.
6. **Do not push.** Auto-commit is local only unless the user asks for a push.

## Guardrails

- Never commit passcodes, real device UIDs or names, LAN IP addresses, raw or sensitive captures, or build artefacts. See [`rules/privacy-local-first.md`](../rules/privacy-local-first.md).
- Never use `--no-verify` to bypass hooks; never amend, rebase or force-push without being asked.
- If a check fails and cannot be fixed in scope, report it honestly; do not pretend the commit is verified.
