# Questions, answers, and what a person asked for

There are two directions. Keep them apart and beside each other.

- **Needs you**: the team waits for the person.
- **Your requests**: the person waits for the team.

## A question

1. The question in one line, as a question. One question for each card. Below it one line that says what it is about (`cfc-about`).
2. Two to four options side by side: what it means, the work, the cost, how to undo it. Mark the recommended one with a chip, make its button the dark one, and say in one line why this one. If your sources recommend none, mark none and say what would decide it. Above the question stand two chips: "Waiting for you" and the day; without a day, "no date set".
3. What waits for it, and until when.
4. The page never chooses by itself, also not when time runs out.

## An answer shows where it stands

Exactly these states, in these words. A state is set only when its line is true.

| State | Only when |
|---|---|
| **Saved** | the answer is safely on disk |
| **Delivered to run 12** | that run itself confirmed the number and the checksum of the answer |
| **Applied** | the same run says that it works with it |
| **Saved, session ended** | the run ended or gives no sign. The next run asks again and shows the last choice |
| **Expired** | the time passed or the question was taken back. The question takes no more answers |

- "Delivered" never means "we sent it". If the confirmation is lost, "Saved" stays.
- A changed question gets a new number. An old answer never fits a new question.
- An answer can be changed until it is applied. After an answer the focus stands on "Change it", so the keyboard stays in the card.
- The page does not prove who answered.

## What a page may never answer

A merge, a release, a deletion, access to a secret. Such a question says so and says **where** it must be answered, for example in the terminal of the lead. It has no answer buttons.

## Three kinds of page, three ways to answer

| The page | Buttons | Says |
|---|---|---|
| **Live**: a service listens | yes, and `data-cf-live` on `<html>` | the states above |
| **Sent as a file**, a real question | **no buttons** | "This page sends nothing. Answer in ..." with the place and the words that are enough: "Answer in the chat where you got this page: 'by itself' or 'button'". Start from `templates/question-sent.html`. If you do not know the place, ask before you send |
| **A drawing or sample** | yes, and `data-cf-sample` on `<html>` | "Sample. Nothing is sent." beside them, and "in this browser only" as the state |

A button on a sent page is a trap: the reader sees "Saved", and nobody hears it.

## The markup

```html
<section class="cfc-card cfc-ask" id="pay" data-level="up" data-pad>
  <div class="cfc-row" data-gap="s" data-when="open"><span class="cfc-chip" data-state="needs-you"><i class="cfc-mark" data-state="needs-you" aria-hidden="true"></i>Waiting for you</span><span class="cfc-date" data-due="today">today, 17:00</span></div>
  <h2>Which card service takes the payments?</h2>
  <div data-when="open"> options with <button class="cfc-btn" data-cf-answer="Harbour Pay">Choose Harbour Pay</button> </div>
  <div data-when="saved" class="cfc-answer" hidden> You chose <b data-cf-said></b> and the steps </div>
</section>
```

`cf-ui.js` shows the saved state, takes "Waiting for you" away and sends the event `cf:answer` with `{id, value}`. A real service listens, stores the answer and sets the steps.

## Your requests

One request holds: the words of the person, short and unchanged, the day and the place, the state, who has it, a date, links to its tasks.

| State | Means | Closes it |
|---|---|---|
| Received | written down, nobody has it yet | |
| In progress | somebody has it | |
| Done | | a proof: what, where, when |
| Not done | | a written decision with its reason |

- One message with several points is several requests under one head.
- Never write better words than the person used. Cut, but do not change.
- No update for two days: mark it.
- "Reopen" is one press.
- On Home it is a short group that collapses: how many open, without an update, done since the last visit, the oldest. The full list stands under Work.
