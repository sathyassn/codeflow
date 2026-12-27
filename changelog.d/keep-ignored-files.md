### Fixed

<!-- codeflow:release-impact patch -->
- **`codeflow integrate` and `codeflow init --workspace` no longer write over
  ignored files.** Git deletes an ignored file or folder when the branch it
  checks out has an entry at that place, and it keeps no copy. Both commands
  now compare the ignored files with every state they will write, before they
  change anything, and stop with the name of each one in the way. That covers
  an ignored folder where a file goes, an ignored file where a folder goes,
  an ignored link, and a name that differs only in case when `core.ignoreCase`
  is true or the file system ignores case; on macOS also a name that differs
  only in its Unicode form. Move the named files out of the working tree, or
  commit them, and run the command again.

<!-- codeflow:release-impact patch -->
- **`codeflow work release` saves patches that Git can apply, whatever your
  Git settings, and stops before it would lose anything it cannot save.** An
  external diff program, a text conversion, forced colour or another prefix no
  longer changes the saved patches. Before the reset, release applies both
  patches to a scratch copy and checks that they give back the staged and the
  working content exactly. It stops, with the name of each file, when ignored
  content is where the reset writes, or when a file the reset rewrites or
  removes carries an extended attribute, which the bundle does not save. Copy
  such a file out or commit the work, and run the command again. Before the
  reset, release moves every file the reset would rewrite and every new file
  it saved into a folder beside the recovery bundle. A file you saved again in
  the meantime keeps its new content there and is named in the output.
  Anything else untracked, such as an empty folder, stays where it is and is
  named too.
