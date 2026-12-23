### Changed

<!-- codeflow:release-impact minor -->
- **One guide decides what happens when a check fails or an issue turns up.**
  The shipped rules said in several places that every red check must be fixed
  before a merge. One section of `workflow-discipline.md` now decides: correct
  a wrong test, fix a show stopper before shipping, bring a missed "must"
  criterion to the operator with three options, ship everything else with a
  task, an owner and a date, and repair a failed environment without holding
  the work. Security faults, data loss and harm to customer data still block,
  and a check that the host requires stays required. A check that ran nowhere
  is still owed, with an owner and a date. The other rules and
  skills link to the guide. The task and epic templates mark each acceptance
  criterion `(must)` or `(can follow)`; one without a mark counts as "must",
  so existing records stay valid. A tag such as `(journey)` right after the
  mark still counts. `codeflow update` brings the new texts.
