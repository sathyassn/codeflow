## Materiality and prioritization

Discovery is broad; action is selective. Finding, substantiating, classifying
severity by consequence apart from confidence, prioritizing, routing, the
critical path and out-of-scope observations are stated once in the workflow
discipline rules, "Find broadly"; the material and nit definitions are in
their "Review verdicts" section. What this section adds for the duo:

Whether an issue holds the merge, and what a deferral needs, is stated once
there in "When a check fails or an issue turns up". Collect uncertain
candidates instead of interrupting the peer for each observation; the primary
reads the batch once at the next checkpoint (the batch landing or the epic
close). One task per nit and preference-only backlog entries are invalid.

Dispatch is not disposition. A background task, notification promise, relay
idle signal, or transport completion does not close the batch; the host waits
for the actual bounded peer result and verifies native provenance plus content
before reporting the checkpoint complete.

General reviews retain `blocker | major | minor`: blocker and major findings
lead the report; cosmetic, stylistic, and personal-preference nits are minor,
appear afterward, and do not prevent approval when they are the only findings. Security reviews retain their CVSS-aligned
`critical | high | medium | low | info` severity and independent confidence;
when a general review consumes a security verdict, a confirmed or likely
critical/high security finding is a blocker.
