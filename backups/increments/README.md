# RedOx incremental recovery

These bundles contain original Git objects, not a checkout or patches synthesized from main. The required starting revision is 017f5394d15f78c48da66ed1247332f2e832d55d. It is not supplied in this branch. Start from any trusted clone that contains that commit. In that clone, run git bundle verify and then git bundle unbundle for each item in order (resolve the tip stated by list-heads):

1. tile-atlas-play.bundle → 3868239
2. nav-via-route.bundle → a091f35
3. physics-surface-friction.bundle → ff2eef1
4. saved-actor-search.bundle → cb7eb47
5. imported-skin-play.bundle → 360d53b
6. imported-play-vulkan.bundle → 9c1d65e
7. viewport-depth-cycle.bundle → b05aec1
8. drop-box.bundle → 1ce1cec
9. Extract tile-channels.bundle from ../redox-99d9592-incremental.zip → 99d9592.

The newer reported d9502ff/c20bc9c/90cb976 are not included. Do not treat this backup as main or as a finished Gate 3 release.
