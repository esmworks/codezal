# Codezal

A coding agent for the terminal, written in Rust. It runs on your machine, works with the model provider you
choose, and speaks the Agent Client Protocol (ACP), so editors and other tools can drive it as well as its own
terminal interface.

```bash
npm install -g @esmworks/codezal
export ANTHROPIC_API_KEY=...   # or OPENAI_API_KEY, or OPENROUTER_API_KEY
codezal                        # terminal UI
codezal exec "explain this repository"
codezal acp                    # for editors and other ACP clients
```

Builds exist for macOS and Linux on arm64 and x64, and for Windows on x64. On Windows, commands run in Git Bash,
so Git for Windows must be installed. See https://github.com/esmworks/codezal for documentation.

Licensed under the Apache License 2.0. "Codezal" is a trademark of Esmworks.
