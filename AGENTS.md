# Working in B for Brahmin

The Rust library owns behavior shared by the terminal and desktop apps. See
[CLAUDE.md](CLAUDE.md) for the architecture, deployment invariants, and release process.

## Document each change

- Give every source module or script an opening description of its responsibility.
- Document new or changed public functions, types, and fields. Describe what callers
  can rely on, including meaningful defaults, side effects, and errors. Include
  examples when an API is easy to misuse.
- Explain non-obvious invariants and decisions next to the code. For filesystem and
  persisted-state changes, cover ownership, compatibility, and what happens if an
  operation fails partway through. Update existing comments when the behavior changes.
- Use readable names and straightforward control flow. Keep edits focused so
  documentation and behavior can be reviewed together.
- Update user-facing descriptions in the README and applicable man pages when
  behavior changes. For new UI text, use the translation workflow in
  [locales/README.md](locales/README.md).

## Double-check each change

1. Trace the change from its normal entry points. Check each affected frontend and
   review the diff against the intended behavior.
2. Exercise the changed behavior. Cover the regression or failure path when existing
   tests miss it. Use temporary directories or fixtures for filesystem tests. For
   packaging and maintenance scripts, also run the relevant script checks.
3. Run `make check` before completion. It runs Clippy and tests for the library
   and both frontends, checks public library documentation coverage, builds the
   Rust documentation, runs its examples, and checks Git diff whitespace.
   Installing the declared Rust toolchain includes Clippy.
4. Report what passed and identify any checks or manual scenarios you could only
   partially verify.
