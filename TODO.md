# TODO

From the self-review on 2026-12-29. Only item 5 was reproduced; the others come from reading the code against ZapFast's source. Each fix needs a test.

## Fix first

- [ ] 2. `new` can return old messages as new: when ZapFast downloads older history, and when it merges a contact's privacy id into the phone-number chat (the messages are copied under a different chat id, so comparing `chat` and `id` does not catch the repeat).

## Fix next

- [ ] 3. Missing details: calls lack `status`, `video` and `duration` (a missed call cannot be told apart), and polls lack `options`.
- [ ] 4. `chats --unread` misses chats marked unread by hand (`marked_unread` column).
- [ ] 5. Argument errors from clap are plain text, although `--help` promises JSON on stderr.
- [ ] 6. Search does not fold accents (`ecole` misses `école`) and skips `$.card.document.file_name`.

## Smaller

- [ ] 1. Locked-chat text can leak through quotes. A reply can quote a message from another chat (`quoted.chat`), and `select` in `src/query.rs` prints that text without checking whether the source chat is locked.
- [ ] No tests for `start`, command handling or `src/store.rs`.
- [ ] Clippy is not installed, so the linter has not been run.
- [ ] Check whether `sender_name` is empty for senders known only by a privacy id (not verified).
- [ ] `key_for` tries the parent folder's key before the redirected folder's; ZapFast does the reverse.
