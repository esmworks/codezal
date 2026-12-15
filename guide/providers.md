# Models and providers

This page covers how codezal picks a provider and model, where keys are kept, the config file, and how thinking, context windows and cost are set.

## Wire formats and provider choice

Codezal talks to three wire formats: OpenAI Chat Completions (which most OpenAI-compatible endpoints serve), OpenAI Responses and Anthropic Messages. It picks a provider in this order:

1. A provider an ACP client sets with `providers/set` (`apiType` `openai` for Chat Completions, `_openai-responses` for Responses, `anthropic` for Messages; `_meta.model` names the model).
2. The model picked last in the terminal UI, while its provider still has a key.
3. `provider` in `~/.codezal/config.json`.
4. The first of `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` and `OPENROUTER_API_KEY` that is set.

`CODEZAL_MODEL` overrides the model.

## Keys

Besides those, codezal knows Anthropic, OpenAI, OpenRouter, OpenCode Go, DeepSeek, Moonshot AI, Z.ai, xAI and Groq by their usual key variables, and `providers` in the config file adds any other.

- A key typed into the terminal UI is first checked by asking the provider for its models, then kept in `~/.codezal/auth.json`, a file only you can read (mode 0600).
- Ctrl+D in the provider list forgets it.
- A saved key wins over the environment's.

### Several keys for one provider

A provider may have several keys, from several accounts.

- Requests go with the first key. When it reaches its limit (a 429 or 402 answer) or is refused, it rests, for the wait the provider names, a minute after a rate limit or an hour after a spent quota, while the next key takes over at once. The first is used again as soon as it works.
- Keys are kept in `auth.json` as `spares` beside the first key.
- An ACP client adds or removes one with `"spare"` in `_codezal/providers/login` (`true`) and `_codezal/providers/logout` (its place in the list).
- The provider list shows each spare by its last four characters only, as the desktop app does under Settings › Connection, where Add spare and Remove change them.
- An `apiKeyCommand` that prints several lines gives several keys.

### Other providers

**Other** in the provider list adds one at an address of your own, OpenAI or Anthropic compatible (a local server, a gateway). It asks for its kind of API, its address, a name and its key, which may be left empty for a server that needs none.

- The provider is asked for its models first and kept only when it answers (one that answers but lists none, such as some gateways, is kept with a note saying so).
- It is kept in `~/.codezal/providers.json` (in the format of `providers` below, without the key), so `config.json` stays as you wrote it; a provider of the same id there wins.
- Ctrl+D on its row, pressed twice, removes it again with its key; on one of `config.json` it only forgets the saved key.
- The desktop app asks the same in one form, under Settings › Connection › Other provider, and removes one again from its row with two presses of Remove.

## The config file

A config file looks like this; a key is named in it, never written:

```json
{
  "model": "my-model",
  "models": ["my-model", "my-other-model"],
  "provider": { "apiType": "openai", "baseUrl": "http://localhost:11434/v1", "apiKeyEnv": "MY_KEY" },
  "providers": {
    "work": { "name": "Work gateway", "apiType": "anthropic", "baseUrl": "https://llm.example.com",
              "apiKeyEnv": "WORK_KEY", "models": ["claude-sonnet-5-5"] }
  },
  "contextWindows": { "my-model": 128000 },
  "defaultMode": "full-access",
  "thinking": "high"
}
```

### Keys from a command

Instead of a variable, `apiKeyCommand` names a command that prints the key, so it can stay in a password manager or the system keychain: `"apiKeyCommand": "security find-generic-password -s work-llm -w"` on macOS, or `"op read op://Private/work-llm/key"`.

- It runs once per start of codezal, through `sh -c` (`cmd /C` on Windows), and wins over the variable.
- When it fails, the reason is shown with the config's other problems, never what it printed.
- Only `config.json` may name one: a command in `providers.json`, which a client writes, is not run.

## Thinking

`thinking` sets how hard the model thinks: `low`, `medium`, `high`, `xhigh` or `max`.

- Anthropic models get it as their effort level, with a summary of their reasoning shown.
- OpenAI's APIs get `reasoning_effort` (`xhigh` and `max` become `high`).
- Left out, each model thinks as much as it does by default.

## Context windows

Each model has its own. The list from [models.dev](https://models.dev) that codezal comes with (and `codezal prices update` refreshes) gives the window of the models these providers sell, so a session that moves to a model with a smaller window compacts in time for it.

- A model no list has, such as a local one, is given its window in the config under `contextWindows`, by `provider::model` or the bare model id.
- `contextWindow` sets one window for every model the config says nothing else about, over the list's.
- With none of these, a model is taken to have 200,000 tokens.

## What a session costs

Codezal comes with the prices of the models these providers sell, taken from [models.dev](https://models.dev), and adds up what each model call costs, subagents and compaction included. The TUI's status line shows the total, and it is kept with the session.

- Nothing is fetched to do this.
- `codezal prices update` fetches the list anew into `~/.codezal/prices.json`, used from the next start on.
- A model no list has, or one you pay another rate for, is priced in the config, in US dollars per million tokens, by `provider::model` or the bare model id; the cache rates are the input rate when left out:

```json
{ "prices": { "work::claude-sonnet-5-5": { "input": 2, "output": 10, "cacheRead": 0.1, "cacheWrite": 2.5 } } }
```

### Usage log

Every model call is also added to `~/.codezal/usage.jsonl`, one line with its session, model, tokens and, when the price is known, cost, so tokens of unpriced models are counted too. `_codezal/usage` sums it by day and by model.
