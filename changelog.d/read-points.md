### Fixed

<!-- codeflow:release-impact patch -->
- **A guard that has begun to refuse at its time limit no longer lets the
  command through.** Its check could finish while the refusal was being written
  and then end the guard with "allowed". The first answer now counts, and the
  reason is written in full or until its short time to write ends.

<!-- codeflow:release-impact patch -->
- **The docs portal build now also fails when all search files are there but a
  search finds nothing.** With search on, the build looks for words of the
  portal's own pages in each language, with the script the search box loads.
