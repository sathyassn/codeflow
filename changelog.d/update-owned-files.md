### Fixed

<!-- codeflow:release-impact patch -->
- **`codeflow update` deletes only files it wrote itself.** A file that was
  already in place with the shipped content when update or init first
  recorded it now stays when it is no longer shipped or its `[ui]` part is
  dropped, and update names it once in its output. An update that was cut off
  before it saved its record no longer leaves files behind that a later run
  cannot remove, and dropping a file whose `.new` proposal is still open keeps
  your file and the proposal, named in the output, instead of stopping the
  update.
