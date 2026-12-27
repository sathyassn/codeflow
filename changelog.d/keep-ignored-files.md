### Fixed

<!-- codeflow:release-impact patch -->
- **`codeflow integrate` and `codeflow init --workspace` no longer write over
  ignored files.** Git deletes an ignored file or folder when the branch it
  checks out has an entry at that place, and it keeps no copy. Both commands
  now compare the ignored files with every state they will write, before they
  change anything, and stop with the name of each one in the way. That covers
  an ignored folder where a file goes, an ignored file where a folder goes,
  and, when `core.ignoreCase` is true, a name that differs only in case. Move
  the named files out of the working tree, or commit them, and run the command
  again. Names that differ only in Unicode normalisation are not compared.
