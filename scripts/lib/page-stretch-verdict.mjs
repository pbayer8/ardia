export function judgeRound({ heldPx, leftPx, hit, nativeGapMs, innerWheels, innerScrolledPx }, { exerciseGapMs, postedPx }) {
  if (heldPx === null || heldPx > -5) return { status: "not-exercised", why: "the measured gesture didn't stretch the page before its lift" };
  if (!Number.isFinite(nativeGapMs) || nativeGapMs < 0 || nativeGapMs > exerciseGapMs) {
    return { status: "not-exercised", why: `the second touch was posted ${nativeGapMs} ms after the lift, outside 0 to ${exerciseGapMs} ms` };
  }
  if (!innerWheels) return { status: "not-exercised", why: "the second scroll never reached the iframe" };
  const problems = [];
  if (leftPx !== 0) problems.push(`the page stayed stretched by ${leftPx} px`);
  if (hit !== "band") problems.push(`a click on the drawn band reached ${hit ?? "nothing"}`);
  if (innerScrolledPx !== postedPx) problems.push(`the iframe scrolled ${innerScrolledPx} px of the ${postedPx} posted`);
  return problems.length ? { status: "failed", why: problems.join("; ") } : { status: "ok" };
}
