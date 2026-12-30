## Review findings and repair

Read this section when a change fixes a defect, when a review is briefed, and
when review findings are written or acted on. Its review rules are the
working method for every route.

### Repair

A defect fix states the evidenced mechanism, the relevant conditions and the
remaining uncertainty in one sentence, and adds a regression test that fails
before the fix and passes after (Required verification, regression tests for
each fixed defect). The cause counts as found only when the evidenced
conditions are sufficient to produce the failure; reproduce safely where
feasible, otherwise record the strongest evidence and the reproduction limit.
For a defect that resists a first glance, run the probe in
[blocker navigation](blockers-and-gates.md) before hypothesising. Never mask a
violated contract to make a check pass: a catch, fallback, weakened or skipped
test, or retry is a fix only when it implements the contract's required
failure behavior.

### Change impact

This is the full form of the impact rule in
[design and implementation quality](design-implementation.md). List the
candidate impact set (callers, consumers, upstream inputs, downstream effects,
sibling code with the same mechanism, data and schema, configuration, tests,
docs), refine it during verification into the actual impact set, and classify
analogous occurrences by mechanism and materiality. Same-cause occurrences
to fix now are repaired together; other discoveries route
through `fix now`, `track once` or `drop` under [materiality](materiality.md);
separately authorized work gets its own branch, started where
`.codeflow/rules/worktrees.md` "Where a branch starts" says. Run the tests of
the change's dependents and consumers and of the journey the change sits in,
and verify each same-mechanism sibling repaired with it; the consumers' checks
are the targeted tests "Prove it at every surface" defines.

### Findings and remedies

Every blocker or major finding carries the smallest evidenced remedy and its
verification criterion, or, when the remedy is uncertain, the required outcome
and a bounded diagnostic next step; a finding that is an operator decision or
a design question carries the options instead. The reviewer stays read-only,
never writes a redesign or a new `DESIGN_INTENT` to fill the field, and never
reopens settled design without a demonstrated defect. A missing remedy on a
minor is not incompleteness. There is no second flag for blocking. The security reviewer's
`remediation` field is the same duty under its existing name.

A review brief names the unit, its full range as `<base>...<head>`, the
criteria, the remedy expected on every blocker and major finding, and the
provenance the reply must carry. It asks for the one holistic pass
`.codeflow/rules/workflow-discipline.md` defines under "Review verdicts" and
"Ground it in evidence" (what to read, how to look, and that the named scope
is a floor), naming that file so the seat opens it. Findings from earlier
rounds enter the brief as checks within that pass, never as its whole scope.
The reviewer returns the verdict, the findings with their remedy, what was
verified and what was not verified; the verdict names the head it covers and
what the pass widened. Every review and consult brief, same-family or
cross-family, follows this contract, and the findings it returns live in
the one findings record linked from the PR; `cf-herdr` states how a review seat runs
in Herdr.

### Review rounds

The review stages, the one check of the repair by the finder, what happens
to a fault that check still finds, and the pre-review sibling sweep are stated once in
`.codeflow/rules/workflow-discipline.md` "Review verdicts"; which findings
hold the merge, in its "When a check fails or an issue turns up". This section
covers what the builder does with findings. The builder collects the findings into one dependency-ordered batch
with provenance preserved, deduplicates them by mechanism, evaluates each
proposed remedy against the diagnosed mechanism and the impact set, and
records accept, modify or reject with the reason. Rejecting a remedy never
closes the finding or waives a gate; a disputed finding returns with evidence
to the reviewer who raised it. Conflicting remedies are investigated against
the mechanism, the impact evidence and the accepted contract. One consolidated
decision goes to the operator in the departure form under
[blocker navigation](blockers-and-gates.md) only when resolution needs
operator-owned intent, authority or risk acceptance.

Apply the accepted batch as one apply-and-verify cycle (separately authorized
work from Change impact stays separate) and re-verify the impact set. The finder
confirms each material fix on the delta, as "Review verdicts" in
`.codeflow/rules/workflow-discipline.md` says. A cycle that introduces an attributable regression is a failed cycle. The required gates and the [completion](completion.md) section
are unchanged.

A unit gets one review, one repair and one check of the repair. If the check
still finds a material fault, the work is cut smaller, or it goes out with an
owner, a date and a follow-up task for the repair. A fault in privacy or security, or one that
loses data, still holds the merge. Never accept a fault silently: the choice
and its reason go in the findings record.
