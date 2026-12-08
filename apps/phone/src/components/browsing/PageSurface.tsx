import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Platform, StyleSheet } from "react-native";
import { ARRIVAL_COVER_ID, forgetNativeHosting, notePageHosted, OPENING_COVER_ID, pageCoverHidden, pageDrawn, pageHostedNatively, pageOpenFailed, pageStateChanged, pageToneChanged, swipedPastHistory } from "../../state/browse/store";
import { useArrivalCover, useNavigation, useOpeningCover, usePageArriving, usePageCovered, usePageTone, usePageVeiled } from "../../state/browse/hooks";
import { shownTone } from "../../lib/pageTone";
import { destinationPageFailed, useDestinationCover } from "../../state/browse/destination";
import { pageNavigation, registerPageHandle, type PageState, type PageTone } from "../../state/pages/store";
import { tabSavedState } from "../../state/tabs/store";
import { useMiniPlayerRoom } from "../../state/media/store";
import { useToastRoom } from "../../state/toasts/store";
import { useCanReopen } from "../../state/tabs/hooks";
import type { BrowserTab } from "../../state/tabs/tabModels";
import { usePreferences } from "../../state/settings/hooks";
import { pageSwipe } from "../../state/settings/settingsRules";
import { nativeLookColors } from "../../lib/profileLook";
import { PageView, usePageTheme, useProfileLook, useTheme, type PageViewHandle } from "../ui";

export function PageSurface({ tab, toneBottom, toneSamplingPaused, obscured, fittedBottom, summaryBottomInset, topClearance, pinsSafeArea, parked, onLaidOut, testID }: { tab: BrowserTab; toneBottom: number; toneSamplingPaused?: boolean; obscured?: { top: number; bottom: number }; fittedBottom?: number; summaryBottomInset?: number; topClearance?: number; pinsSafeArea?: boolean; parked?: boolean; onLaidOut?: () => void; testID?: string }) {
  const handle = useRef<PageViewHandle>(null);
  const miniPlayerRoom = useMiniPlayerRoom((s) => s.room);
  const toastRoom = useToastRoom((s) => Platform.OS === "android" ? s.room : 0);
  const theme = useTheme();
  const pageTheme = usePageTheme();
  const look = useProfileLook();
  const summaryLook = useMemo(() => ({ ...nativeLookColors(look, theme.dark), dark: theme.dark }), [look, theme.dark]);
  const id = tab.id;
  const swipe = usePreferences((p) => p.swipeNavigation);
  const canReopen = useCanReopen();
  const veiled = usePageVeiled(id);
  const covered = usePageCovered(id);
  const arriving = usePageArriving(id);
  const arrivalCover = useArrivalCover();
  const openingCover = useOpeningCover();
  const destinationCover = useDestinationCover(id);
  const tone = usePageTone(id);
  const failed = useNavigation(id, (n) => n?.failure != null);
  const pageTone = failed ? null : shownTone(tone, tab.themeColorHex);
  const colorTop = pageTone?.top ?? pageTheme.canvas;
  const colorBottom = pageTone?.bottom ?? pageTheme.canvas;
  const covers = obscured !== undefined;
  const obscuredColors = useMemo(() => (covers ? { top: colorTop, bottom: colorBottom } : undefined), [covers, colorTop, colorBottom]);
  const obscuredTop = obscured?.top;
  const obscuredBottom = obscured?.bottom;
  const obscuredInsets = useMemo(() => (obscuredTop === undefined || obscuredBottom === undefined ? undefined : { top: obscuredTop, bottom: obscuredBottom }), [obscuredTop, obscuredBottom]);
  const toneInsets = useMemo(() => ({ top: 0, bottom: toneBottom }), [toneBottom]);
  const onSwipedPastHistory = useCallback((direction: "back" | "forward") => swipedPastHistory(id, direction), [id]);
  const onPageState = useCallback((state: PageState) => pageStateChanged(id, state), [id]);
  const onPageTone = useCallback((next: PageTone) => pageToneChanged(id, next), [id]);
  const onPageDrawn = useCallback((document?: number) => pageDrawn(id, document), [id]);
  const onPageError = useCallback(
    (error: { code: string }) => {
      destinationPageFailed(id);
      pageOpenFailed(id, error.code);
    },
    [id],
  );
  const onPageCoverHidden = useCallback((reason: "drawn" | "cap", found: boolean, cover?: string, document?: number) => pageCoverHidden(id, reason, cover, found, document), [id]);
  const [setup] = useState(() => ({ url: tab.url, title: tab.title }));
  const [restoration, setRestoration] = useState(() => {
    const deferred = Platform.OS === "android" && pageNavigation(id)?.isLive === true;
    return { deferred, saved: deferred ? undefined : (tabSavedState(id) ?? undefined) };
  });
  const onSavedStateNeeded = useCallback((pageId: string) => {
    if (pageId === id) setRestoration({ deferred: false, saved: tabSavedState(id) ?? undefined });
  }, [id]);
  const surfaceMounted = useRef(false);
  const onPageHosted = useCallback(() => {
    if (surfaceMounted.current) pageHostedNatively(id);
  }, [id]);
  useLayoutEffect(() => {
    notePageHosted(id);
    forgetNativeHosting(id);
    surfaceMounted.current = true;
    return () => {
      surfaceMounted.current = false;
      forgetNativeHosting(id);
    };
  }, [id]);
  useEffect(() => {
    registerPageHandle(id, handle.current);
    return () => registerPageHandle(id, null);
  }, [id]);
  return (
    <PageView
      ref={handle}
      testID={testID}
      style={veiled ? [StyleSheet.absoluteFill, styles.veiled] : StyleSheet.absoluteFill}
      onLayout={onLaidOut}
      pageId={id}
      initialUrl={setup.url}
      title={setup.title}
      isPrivate={tab.isPrivate}
      savedState={restoration.saved}
      waitForSavedState={restoration.deferred || undefined}
      onSavedStateNeeded={onSavedStateNeeded}
      toneInsets={toneInsets}
      toneSamplingPaused={toneSamplingPaused}
      obscuredInsets={obscuredInsets}
      fittedBottomInset={fittedBottom}
      summaryBottomInset={summaryBottomInset}
      floatingBottomRoom={miniPlayerRoom + toastRoom}
      summaryLook={summaryLook}
      obscuredColors={obscuredColors}
      topClearance={topClearance}
      pinsSafeArea={pinsSafeArea}
      parked={parked}
      swipeNavigation={pageSwipe(swipe)}
      closesOnSwipeBack
      reopensOnSwipeForward={canReopen}
      onSwipedPastHistory={onSwipedPastHistory}
      pullToRefresh
      surfaceColor={pageTheme.canvas}
      onPageState={onPageState}
      onPageTone={onPageTone}
      onPageDrawn={onPageDrawn}
      onPageHosted={onPageHosted}
      onPageError={onPageError}
      coverNativeId={destinationCover ?? (covered ? (arriving ? (arrivalCover ?? ARRIVAL_COVER_ID) : (openingCover ?? OPENING_COVER_ID)) : undefined)}
      onPageCoverHidden={onPageCoverHidden}
    />
  );
}

const styles = StyleSheet.create({ veiled: { opacity: 0 } });
