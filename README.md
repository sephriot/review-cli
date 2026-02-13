# review

Interactive PR review powered by Claude.

## Usage

```
review [OPTIONS] [PR_REF]
```

### Arguments

- `PR_REF` — PR reference: URL, `owner/repo#123`, or bare number. Omit to select interactively from your pending review requests.

### Options

- `--prompt <PROMPT>` — Path to a custom review prompt template
- `--dry-run` — Run the full flow without posting to GitHub
- `--no-sound` — Disable sound notifications
- `--verbose` — Show Claude's streaming output
- `--timeout <TIMEOUT>` — Timeout for Claude subprocess in seconds (default: 300)

## Requirements

- [gh](https://cli.github.com/) CLI (authenticated)
- [Claude CLI](https://docs.anthropic.com/en/docs/claude-code)

## License

MIT
