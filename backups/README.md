# RedOx recovery checkpoint

This archive preserves the original 236 development commits from after `f2335cec8a65643e9a0e72afee607039675cd67d` to `e8b78c10192983f75bbe09b2845ea54891e482c9`. The latter's source tree matches the already published `main` snapshot `ab25fd5b2d78bfd23080a40f54a787d2dee545a5`. This is not a release or a claim that later Gate 3 work was recovered.

From a clone containing the prerequisite: `git bundle verify backups/RedOx_Full_History_Final.bundle`, then `git fetch backups/RedOx_Full_History_Final.bundle HEAD:refs/heads/recovered/redox-e8b78c1`.

Bundle SHA-256: `d3fd0bf51c245556dd331c229c3f6394728bd72d39652366a2574259d5fa8ca9`.
