# This repository's own additions to the shared treefmt-config modules.
{
  settings.formatter.file-length.excludes = [
    # These files were over the limit before treefmt checked every file; splitting them is separate work.
    "crates/github-gateway/src/github_client.rs"
    "crates/github-gateway/src/approval/store.rs"
    "crates/github-gateway/src/git.rs"
    "crates/github-gateway-protocol/src/request.rs"
    "crates/github-gateway-protocol/src/response.rs"
  ];
}
