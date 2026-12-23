### Changed

<!-- codeflow:release-impact none -->
- **Upgrade note: on a private GitHub repository `codeflow ci` needs
  `CODEFLOW_CI_TOKEN`.** This holds since 4.0.0, so for 4.1.0 and this release
  too; the behavior is unchanged here. The step that runs `codeflow ci` needs
  `CODEFLOW_CI_TOKEN: ${{ github.token }}` under `env`, and its job needs
  `permissions: contents: read`. `codeflow update` adds the line to the shipped
  `codeflow-policy.yml`. When you have edited that file and the change does not
  merge, the line stays in the `.new` file until you take it over. A workflow you
  wrote yourself is never changed, so add the line there by hand. Without it the
  check stops under `ci.destination_unavailable` and names the missing variable.
  See "Read token for `codeflow ci`" in `docs/adoption.md`.
