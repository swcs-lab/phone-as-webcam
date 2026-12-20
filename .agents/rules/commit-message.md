# Rule: commit messages

Write commit messages from the actual diff / staged changes using Conventional Commits.

## Format

1. **Title:** `<type>(<scope>): <short description>` or `<type>: <short description>`
   - Breaking changes: append `!` immediately before `:` (`<type>(<scope>)!: ...` or `<type>!: ...`) only when backward compatibility breaks.
   - Allowed types (use only these exact types):
     - `feat`: new features or functionality
     - `fix`: bug fixes
     - `refactor`: code restructuring without changing behavior or adding features
     - `perf`: performance optimizations
     - `test`: adding or updating tests
     - `chore`: maintenance, dependencies, build config, or tooling
     - `ci`: CI/CD pipelines, workflows, and deployment scripts
     - `style`: formatting, whitespace, or lint/style fixes without logic changes
     - `docs`: documentation changes only
   - If changes span multiple unrelated modules, omit the scope or use a shared high-level scope and summarize the key areas concisely.
   - Lowercase, imperative mood (`remove`, `fix`, not `removed`/`fixes`), no trailing period.

2. **Blank line:** exactly one blank line between title and body (omit if there is no body).

3. **Body:**
   - **Trivial changes** (typos, pure formatting, single-line config tweaks): omit the body completely.
   - **Non-trivial changes:** 1–3 concise prose paragraphs (2–4 sentences each):
     - Single-context: problem/intent and high-level approach; optionally key choices/edge cases and incidental cleanups.
     - Multi-context: group related areas into 2–3 logical paragraphs explaining what changed and why.
   - **Breaking changes (`!:`):** explicitly explain what breaks compatibility and any required migration steps.
   - **Constraints:** cohesive prose (no bullet points or numbered lists), focus on intent and impact rather than line-by-line narration, and stay strictly grounded in the diff (do not invent ticket numbers, motives, or unverified symptoms).
