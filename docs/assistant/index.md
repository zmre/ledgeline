---
title: AI Assistant
description: "The optional AI assistant: what it does, how to open the chat and use it, picking a profile for a chat, tool rounds and attaching files. Off until you set it up."
order: 65
tags: []
---

# AI Assistant

Ledgeline has an optional chat assistant. It answers questions about Ledgeline and hledger from their manuals, reads your books to answer questions about them, builds tables and charts from exact figures, and proposes changes to your journal that you approve or reject. Every approved change can be undone.

The assistant is off until you set it up. Until then nothing in the app mentions it except Settings → Assistant, which says it is off and how to turn it on. There is no button, menu item or shortcut for it.

It talks to a language model that you choose. The recommended setup is a model running on your own computer or your own network, so your books never leave your machines. Hosted services such as OpenAI, Anthropic, Google Gemini and OpenRouter work too. They start with Help access only: a third-party service can answer general questions but doesn't see your financial details.

What it may do depends on the access level you give it:

- **Help** answers from the manuals and doesn't see your books.
- **Read** also reads your books to answer.
- **Propose** also proposes changes, and nothing is written until you approve it.

A model on your own machine or network starts at Propose. [What the assistant may do](access-and-privacy.md#what-the-assistant-may-do) has the details.

This section has six pages:

- this one: opening the chat, asking questions, picking a profile for a chat, tool rounds and attachments;
- [Setting up the assistant](setup.md): turning it on with a model on your own machine or a hosted service, API keys, the choices one ledger can make, and iPhone and iPad;
- [Access and privacy](access-and-privacy.md): the access levels, what the assistant can and can't reach, and what leaves your machine;
- [Results and saved reports](results.md): the reports it reads, tables and charts from exact figures, charting a table yourself, and keeping a result to run again;
- [Proposed changes](proposals.md): what it can propose, the checks, approving, undo, and changes to many transactions at once;
- [Assistant models](models.md): choosing a model, and test results for each one tried.

## Using it

When the assistant is on, a chat button appears at the right of the top bar.

- <kbd>Mod</kbd>+<kbd>J</kbd> (<kbd>Cmd</kbd> on macOS, <kbd>Ctrl</kbd> elsewhere) shows or hides the chat panel at the side of whatever screen you are on. It works from inside the chat's own text box too, so the key that opened the panel closes it.
- <kbd>g</kbd> <kbd>a</kbd> opens the full Assistant view, with the chat on one side and its results on the other. There, <kbd>Mod</kbd>+<kbd>J</kbd> moves to the message box.

Type a question and press **Send**. **Stop** ends an answer early. The chat header shows the profile in use, whether it is local or hosted, and its access level. **New chat** starts over, and **Changes** lists the changes the assistant has made to these books (see [Undo](proposals.md#undo)).

As the assistant works, the chat shows each step. "Used `totals`" lines expand to the request it made. "Sent to *profile*: …" lines expand to exactly what that tool returned to the model, so you can see what left Ledgeline. For a hosted profile these lines are marked "third party". Some models also show their reasoning under **Thinking**.

Each tool call gets 60 seconds.

Answers are formatted text, with a few limits for safety. Images in an answer are never loaded; they show as `[image: …]`. Links show their full address as text and aren't clickable.

![The chat panel open beside a report: a question, the lookups it took, and the answer](images/panel.png)

### Choosing the profile for a chat

With more than one profile, the chat header has a profile list in place of the name. A chat starts on the profile the books use (see [Turning it on](setup.md#turning-it-on)), and you can pick any other for this chat. The pick lasts until you quit Ledgeline, so New chat keeps it, and it never changes the default in Settings. A key-based service shows in the list only once its key is saved. A ledger that says `enabled = false` offers none.

Picking another profile always starts a new chat. The conversation so far stays behind, so a chat that read your books through a model on your own machine is never handed to a hosted one. If the chat has messages, Ledgeline asks first. Changes it proposed that you haven't approved are dropped, as with New chat, and attached files aren't carried over. Your last message is put back in the box, unsent, so pressing <kbd>Enter</kbd> asks the other model the same question.

### Tool rounds

Answering one message usually takes the assistant a few rounds of lookups: search the manual, run a report, narrow the result, then answer. Each profile sets the most rounds one answer may take, under **Tool rounds**. The default is 10, and it can be anything from 0 to 50.

When the rounds run out, the assistant answers with what it has found so far. Raise the limit if answers keep stopping short, or lower it to keep a slow model from working on one question for too long.

Sometimes a model's reply arrives empty, with no text and no lookup. This usually means the model asked for a lookup in a form its server couldn't read, and the server dropped it. The chat says so, and the model is asked to try again, at most twice per message. Each retry uses one round. If the reply is still empty, the answer stops with an error. Trying again often works; a different model may work better.

A model can also stop after announcing a lookup, such as "Now let me check the purchase:", without making it. The usual cause is the same, a lookup the server couldn't read. When a reply ends like that and rounds remain, the chat says so and the model is asked to make the lookup or give its answer. This happens at most once per message, and uses one round.

At 0 the assistant is a plain chat. It gets no tools, so it can't search the manuals, and it answers from the model's own knowledge and what you type or attach. It can't see your books at any access level.

## Attachments

Click **Attach** beside the message box to add files to your next message. You can also drop files on the chat, or paste them into the message box. The chat takes PDFs, emails saved as `.eml`, images (PNG, JPEG, GIF or WebP), and text files such as CSV. A file can be up to 20 MB, and a conversation holds at most 20.

Ledgeline reads each file on your own device. What it sends to the model depends on the file:

- **PDF.** Ledgeline sends the text. A scan has no text to read, so Ledgeline refuses it and suggests a picture of it instead.
- **Email.** Ledgeline sends the HTML part, which keeps its tables, or the plain text when there is no HTML. It reads PDFs inside the email too. It skips any other files inside, and fetches nothing the email links to.
- **Image.** Ledgeline sends the image itself, and only to a model that reads images.
- **Text file.** Ledgeline sends the text.

Ledgeline keeps only the first 200 KB of a file's text. Click an attached file's name to see exactly what will be sent, with a note about anything left out. With a hosted profile, **Send** stays off until you have opened each file or clicked **Send to** and the service's name.

You can attach files at every access level, so a hosted service at Help sees the files you attach even though it can't see your books. At Propose, the assistant can turn a receipt or an invoice into a transaction or a split. For a PDF, an email or text, it can first ask Ledgeline to check what it read. Ledgeline checks that the lines, tax, fees and tip add up to the total, and that every number appears in the file.

The message you type can be up to 64 KiB. Attach anything longer as a text file.
