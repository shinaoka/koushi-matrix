import assert from "node:assert/strict";
import test from "node:test";

import { parseFootprint, parseVmmapSummary, parseVmmapSurfaces } from "./run-probe.mjs";

const MIB = 1024 * 1024;

test("parseVmmapSummary reads macOS 26 VOLATILE/NONVOL/EMPTY columns and owned unmapped graphics", () => {
  const text = `
Physical footprint:         114.0M
Physical footprint (peak):  784.2M
                                VIRTUAL RESIDENT    DIRTY  SWAPPED VOLATILE   NONVOL    EMPTY   REGION 
REGION TYPE                        SIZE     SIZE     SIZE     SIZE     SIZE     SIZE     SIZE    COUNT (non-coalesced) 
===========                     ======= ========    =====  ======= ========   ======    =====  ======= 
WebKit Malloc                     96.0M    70.0M    69.0M       0K       0K       0K       0K        3 
owned unmapped (graphics)        416.0M   416.0M    28.0M       0K       0K       0K       0K      139 
===========                     ======= ========    =====  ======= ========   ======    =====  ======= 
TOTAL                             70.8G   829.2M   114.0M       0K       0K     128K       0K     3923 
`;
  const s = parseVmmapSummary(text);
  assert.equal(s.footprint, 114 * MIB);
  assert.equal(s.footprint_peak, Math.round(784.2 * MIB));
  assert.equal(s.regions["owned unmapped (graphics)"].dirty, 28 * MIB);
  assert.equal(s.regions["owned unmapped (graphics)"].resident, 416 * MIB);
  assert.equal(s.regions["owned unmapped (graphics)"].count, 139);
  assert.equal(s.regions.TOTAL, undefined);
});

test("parseVmmapSurfaces splits IOSurface mappings by PURGE state and keys them for survival", () => {
  const text = `
IOSurface                   100f00000-101300000    [ 4096K     0K     0K     0K] r--/r-- SM=SHM PURGE=N  
IOSurface                   101300000-101700000    [ 4096K     0K     0K     0K] r--/r-- SM=SHM PURGE=V  
IOSurface                   101700000-101b00000    [ 4096K     0K     0K     0K] r--/r-- SM=SHM PURGE=V  
IOAccelerator               100dd0000-100ddc000    [   48K    48K    48K     0K] r--/r-- SM=SHM  
`;
  const { kinds, keys } = parseVmmapSurfaces(text);
  assert.equal(kinds.IOSurface.count, 3);
  assert.equal(kinds.IOSurface.purge.N.virtual, 4 * MIB);
  assert.equal(kinds.IOSurface.purge.V.count, 2);
  assert.equal(kinds.IOAccelerator.dirty, 48 * 1024);
  assert.equal(keys.size, 3);
});

test("parseFootprint reads the owned unmapped graphics category", () => {
  const text = `
  Dirty      Clean  Reclaimable    Regions    Category
    ---        ---          ---        ---    ---
  28 MB        0 B       388 MB        139    Owned physical footprint (unmapped) (graphics)
  69 MB        0 B      1616 KB          5    WebKit malloc
    ---        ---          ---        ---    ---
 114 MB    3136 KB       390 MB       5883    TOTAL

Auxiliary data:
    phys_footprint: 114 MB
    phys_footprint_peak: 784 MB
`;
  const f = parseFootprint(text);
  assert.equal(f.footprint, 114 * MIB);
  assert.equal(f.categories["Owned physical footprint (unmapped) (graphics)"].dirty, 28 * MIB);
  assert.equal(f.categories["Owned physical footprint (unmapped) (graphics)"].reclaimable, 388 * MIB);
  assert.equal(f.categories.TOTAL, undefined);
});
