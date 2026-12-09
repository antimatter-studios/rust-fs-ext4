### Fixed

- The job memory report stops its sampler on a runner where the sampler is still
  in its `sleep`. The sampler is started under `setsid`, so its pid is also its
  process group's, and a `SIGTERM` sent to the shell alone is handled only when
  that `sleep` returns: the report sometimes left the sampler alive, and `chore
  test:scripts` failed with "the sampler N outlived the report" on a pull request
  that changed nothing in the sampler. The report now terms the process group, and
  falls back to the process on its own where `setsid` made no new group.
