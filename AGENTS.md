# Agent guidelines

Rules for any coding agent working in this repository.

## Testing

- **Tests are not the spec.** A passing test proves only what it checks. Review tests together with the code they cover, with the same scrutiny.
- **No trivial tests.** Every test must guard behaviour that could realistically break. Do not test getters, wiring the compiler already checks, or the standard library.
- **Never test defaults or constants.** A test that restates a default value or a constant only duplicates it and breaks on every intended change.
- **Prove every new test.** Before a test lands, deliberately break the code under test and confirm the test fails, then restore the code and confirm it passes. A test that never failed proves nothing.
