export const tabGridLayout = {
  columnMin: 150,
  columnMax: 260,
  columnSpacing: 14,
  rowSpacing: 18,
  topFade: 14,
  belowHeader: 8,
  sideExtra: 4,
  cellSpacing: 8,
  headerSpacing: 6,
  closePlate: 24,
  closeHit: { width: 36, height: 30 },
  closeGlyph: 13.2,
  selectedEdge: 2.5,
} as const;

export function tabGridCloseSlotFor(hitTarget: number) {
  const reach = (hitTarget - tabGridLayout.closeHit.height) / 2;
  return {
    side: hitTarget,
    reach,
    lead: tabGridLayout.closeHit.width - hitTarget,
    cellSpacing: Math.max(0, tabGridLayout.cellSpacing - reach),
    rowSpacing: Math.max(0, tabGridLayout.rowSpacing - reach),
    topPadding: Math.max(0, tabGridLayout.topFade - reach),
  };
}
