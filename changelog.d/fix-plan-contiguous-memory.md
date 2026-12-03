### Fixed

- **An indirect map too large for its tree is refused before it is built.**
  `indirect_mut::plan_contiguous` filled the whole tree (about 70 MiB at 1 KiB
  blocks) and took a block from the caller for each part of it before it
  refused the count. It now refuses first. Plans that fit are unchanged.
