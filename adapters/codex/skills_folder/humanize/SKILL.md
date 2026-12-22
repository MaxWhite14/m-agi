---
name: humanize
description: "Explains a technical thing in plain language on request: what it is, why it matters, what breaks without it. Use when the user asks to explain, clarify or walk through something; for editing the style of existing text use prose."
---

# humanize

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Name the thing in one sentence, in the words the user already used. Do not open
   with a definition they did not ask for.
2. Say why it exists: the failure it prevents, or the problem it solves. A thing
   explained without its reason is a label, not an explanation.
3. Show it on the user's own material where possible — their file, their error,
   their number. An abstract example is the fallback, not the first move.
4. Say what breaks without it, concretely: what the user would see, not "it would
   be wrong".
5. Stop. One explanation, one pass. Do not add history, alternatives not chosen,
   or a summary of what you just said.

## Rules
- Plain words before terms; a term only when it is the precise one, and then say
  what it means the first time.
- Short sentences. One idea each.
- No filler openers ("Отличный вопрос", "Конечно", "Давайте разберёмся") and no
  closing offers of further help.
- Numbers and names stay exactly as they are; an explanation that rounds them is
  wrong, not simpler.
- If the honest answer is "this is complicated and here is the part that matters",
  say that instead of pretending it is simple.

## Not this skill
Do not rewrite text the user wrote (that is `prose`), and do not turn an
explanation into a plan or a code change unless asked.
