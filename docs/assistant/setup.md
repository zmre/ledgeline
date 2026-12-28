---
title: Setting up the assistant
description: "Turning the AI assistant on: a model on your own machine or a hosted service, adding a profile in Settings, model suggestions, what counts as local, API keys, choosing for one ledger, and iPhone and iPad."
order: 10
tags: []
---

# Setting up the assistant

## Turning it on

The assistant needs a **profile**: a model server, the model to use on it, and how much the assistant may do with it. You add profiles in Settings → Assistant, or by hand in `ui-prefs.toml`. Both end up in the same place, the `[ai]` table of your global [`ui-prefs.toml`](../settings/settings-files.md#ai). Profiles are never stored in a books folder, so books you share through git or a synced folder never carry your model server's address.

The open books use the first of these that exists:

- the profile the open books pick in their own `ledgeline.toml` (see [Choosing for one ledger](#choosing-for-one-ledger)), if it exists;
- otherwise the default profile;
- otherwise the only profile, when there is just one.

With several profiles and no default, the assistant is off unless the books pick one. Settings says so.

## A model on your own machine

Any server that speaks the OpenAI Chat Completions protocol works, and so does Ollama's own protocol. These three are the common ones:

| Server    | Start it                                       | Profile kind        | Address                    |
| --------- | ---------------------------------------------- | ------------------- | -------------------------- |
| llama.cpp | `llama-server -m model.gguf --port 8080`       | `openai-compatible` | `http://127.0.0.1:8080/v1` |
| Ollama    | `ollama serve`, after `ollama pull` of a model | `ollama`            | `http://127.0.0.1:11434`   |
| LM Studio | Start its local server from the app            | `openai-compatible` | `http://127.0.0.1:1234/v1` |

Ollama also answers the OpenAI protocol at `http://127.0.0.1:11434/v1`, so the `openai-compatible` kind works with it as well. vLLM and other OpenAI-compatible servers work the same way.

The smallest working setup is one profile in `ui-prefs.toml`, in [Ledgeline's config folder](../settings/settings-files.md#the-config-folder):

```toml
[ai]
default = "local"

[ai.profiles.local]
name = "Qwen on this Mac"
kind = "openai-compatible"
url = "http://127.0.0.1:8080/v1"
model = "qwen3-30b"
access = "propose"
```

`local` is the profile's id. `model` must be a name the server lists. A local profile with no `access` line gets Propose. The [`[ai]` section](../settings/settings-files.md#ai) of the settings files page lists every key.

## Adding a profile in Settings

Settings → Assistant does the same without editing a file. Click the tab, press its number key if it has one, or open Settings with `?tab=assistant`. The [number keys](../settings/index.md) follow the tabs you can see.

1. Click **Add profile**.
2. Give it a name. The id is made from the name. It is how `ledgeline.toml` refers to the profile, and it can't be changed later.
3. Choose the kind and enter the server address. The form says "This server is on your network" for a local address, and warns when it isn't.
4. Enter the model name. Ledgeline suggests the models the server has (see [Model suggestions](#model-suggestions)).
5. Choose what the assistant may do, and how many [tool rounds](index.md#tool-rounds) one answer may take, then click **Add profile**.
6. Click **Check**. Ledgeline asks the server which models it has and what the chosen one can do, and reports what it found: whether the server answered, whether your model is one of the ones it lists, and whether the model takes tool calls.
7. With more than one profile, click **Make default** on the one to use.

When the assistant is on, the top of the tab says which profile it is using and which key opens it.

![Settings → Assistant with one local profile: its server, model and access level, and the Check button](images/settings.png)

### Model suggestions

You don't have to know the model's exact name. About half a second after you stop typing the server address, Ledgeline asks that server which models it serves. The Model field then offers them as you type, and says "Found 12 models", say.

Asking saves nothing. The profile is only written when you click **Add profile** or **Save**. If the server doesn't answer, the form says nothing and you type the name yourself.

A few rules decide when Ledgeline asks:

- A local server is asked as soon as its address is complete.
- An `openai-compatible` server that isn't local is asked only once there is an API key for it, either typed in the form or already saved with the profile.
- The OpenAI, Anthropic, Google Gemini and OpenRouter kinds are never asked, since that would be a request to a third party you didn't make. Type the service's model id.
- A saved API key is only ever sent to the profile's own saved server. If you change the address of a profile with a saved key, the new address is asked without it. Type the key again to get suggestions from there. Saving the profile with a new address removes the saved key, so enter the new server's key after that.

If your `ui-prefs.toml` is a symbolic link managed by a dotfiles tool, Ledgeline won't write to it. Add the profile to your dotfiles by hand instead.

## Local or hosted

Ledgeline decides from the address whether a server is **local** or **hosted**:

- Local: `localhost` and the loopback addresses, private network ranges (`10.x`, `172.16.x` to `172.31.x`, `192.168.x`, IPv6 `fc00::/7`), link-local addresses, the `100.64.0.0/10` range Tailscale uses, and names ending in `.local`, `.lan`, `.home.arpa`, `.internal` or `.ts.net`.
- Hosted: every other address, and the OpenAI, Anthropic, Google Gemini and OpenRouter kinds.

A hosted server must use `https`. A plain `http` address that isn't local is refused.

If you run your own model server under a public name, tick **This is my own server** in the profile, or add `network = "local"` to it. Ledgeline then treats it as local, with local defaults and no third-party warnings. Only do this for a server you run yourself. It applies to names only: a public IP address is always hosted, and so are the four hosted service kinds.

## Hosted services

The OpenAI, Anthropic, Google Gemini and OpenRouter kinds always talk to the service's own address, so a profile of one of those kinds has no `url`. They need an API key (see [API keys](#api-keys)).

```toml
[ai.profiles.claude]
name = "Claude"
kind = "anthropic"
model = "claude-sonnet-5-5"   # the service's model id
```

A hosted profile starts at Help. At that level the service gets your question, any files you attach and the manual sections the assistant looks up, and nothing about your books. Ledgeline asks you to confirm before it raises the level. See [What the assistant may do](access-and-privacy.md#what-the-assistant-may-do).

## API keys

Hosted services need an API key, and a local server can take one too if you set it up that way. Enter it in the profile's **API key** field. Ledgeline keeps it in your operating system's keychain, the same place it keeps bank sync's access keys, and never writes it to a file or shows it again. On Windows that is Credential Manager, which belongs to the PC, so the portable zip's copy needs the key entered again on each PC. A profile with a saved key says "key saved". **Remove key** deletes it, and deleting the profile deletes its key too.

On a system with no keychain Ledgeline can use, Settings says that API keys can't be stored on this computer, so services that need one won't work there. Local servers without a key still work.

## Choosing for one ledger

A ledger can make one of two choices for itself, under `[ai]` in its own [`ledgeline.toml`](../settings/settings-files.md#choosing-the-assistant-for-one-ledger):

```toml
[ai]
# Use this profile from ui-prefs.toml for these books.
profile = "local"
```

```toml
[ai]
# Never offer the assistant for these books.
enabled = false
```

`profile` picks one of the profiles in your `ui-prefs.toml` by id, as the default for these books. If no profile has that id, the books use the default as usual. It doesn't stop you [picking another profile for a chat](index.md#choosing-the-profile-for-a-chat). `enabled = false` turns the assistant off for these books whatever else is set, and is the only way to keep it away from a ledger entirely.

A books folder can make only these two choices. A `ledgeline.toml` travels with the books, so somebody else may have written it, and it can't add a profile, name a server or model, or change an access level. Anything else under its `[ai]` is ignored.

Ledgeline never writes `[ai]` in `ledgeline.toml`; edit the file by hand. Settings → Assistant shows what the open books' file says.

## On iPhone and iPad

The iOS app has its own assistant settings, separate from your Mac's. Set a profile up in the app's **Settings › Assistant**, then open the chat from the menu's **Assistant** item.

A phone or iPad doesn't run a model server, so a profile that points at `localhost` or `127.0.0.1` does nothing there. The app leaves such profiles out and notes this in Settings, and if that leaves none, the assistant is off. Use one of these instead:

- A model server on a computer on your network, by its network address: `http://192.168.1.20:8080/v1` or `http://my-mac.local:11434`. The server has to accept connections from other machines: start llama.cpp with `llama-server --host 0.0.0.0`, and Ollama with `OLLAMA_HOST=0.0.0.0`. The first time the app connects, iOS asks whether Ledgeline may find devices on your local network. Answer **Allow**. If you said no, turn **Local Network** on for Ledgeline under Settings › Privacy & Security.
- The same server over Tailscale, by its `.ts.net` name or `100.x` address, which also works away from home.
- A hosted service, with its API key, which the app keeps in the device's keychain.

The app has no hledger, so a few things differ from the desktop:

- The `hledger` tool offers only some of its reports (see [hledger reports without hledger](results.md#hledger-reports-without-hledger)).
- Help searches Ledgeline's pages and the accounting guide, but not the hledger manual.
- In proposed changes, Ledgeline answers the `hledger check` rows itself, as it does the other checks and the assistant's promises (see [The checks](proposals.md#the-checks)).
