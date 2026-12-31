### Added

- **A directory block's journal copies are listed as alternate copies.** `PrimitiveAPI::alternate_copies` for a `Directory` structure returns the journal ring's copies of that block, newest transaction first, with each copy's location, journal source and transaction sequence, readable through `Salvage::read_extent`.
