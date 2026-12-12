### Fixed

- The job memory sampler's `start` removes the previous sampler's pid file
  before it starts its own. The wait for the file to appear therefore waits
  for the sampler it had just made; before, a start after another one returned
  at once on the old file, and `report` then stopped the pid written there — a
  dead process, or, once the kernel reused the number, one that was not the
  sampler — while the sampler this job had started kept running. The family's
  `rust-fs-xfs` run 48951861375 measured it as "the sampler N outlived the
  report" ten seconds after the report, on a pull request that changed nothing
  in the sampler. The check here no longer waits a fixed 0.3 s on `kill -0`
  either: a killed process answers `kill -0` until its parent reaps it, and a
  reused number answers for a process that is not the sampler, so `ps` decides
  and `kill -0` stays the fallback for a host with no `ps`.
