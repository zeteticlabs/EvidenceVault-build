// Prints the contrast of every token pair in every look and exits 1 if any falls short.
// Run with `npm run contrast` (Node strips the TypeScript types itself).
import { checkAllLooks } from "../src/theme/contrast.ts";

const results = checkAllLooks();
let failed = 0;
let look = "";
for (const r of results) {
  if (r.look !== look) {
    look = r.look;
    console.log(`\n${look}`);
  }
  const mark = r.ok ? "ok  " : "FAIL";
  if (!r.ok) failed += 1;
  console.log(`  ${mark} ${r.fg.padEnd(18)} on ${r.bg.padEnd(18)} ${r.ratio.toFixed(2).padStart(5)} (min ${r.min})`);
}
console.log(`\n${results.length - failed} of ${results.length} pairs pass.`);
if (failed > 0) process.exit(1);
