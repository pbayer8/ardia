import { memo, useEffect, useState, type ReactNode } from "react";
import { countRender } from "../../state/app/interactionPerf";
import { Dimensions, Image, Platform, StyleSheet, useWindowDimensions, View, type LayoutChangeEvent } from "react-native";
import Animated, { runOnJS, useAnimatedProps, useAnimatedStyle, useSharedValue, withTiming } from "react-native-reanimated";
import { PAGE_COVER, pageAtRest, pageCoverNeeded } from "../../lib/pageCover";
import { usePageTone } from "../../state/browse/hooks";
import { arrivalCovers, documentWasDrawn, takeCutCardWidth, listenForPageDrawn, useBrowse } from "../../state/browse/store";
import { holdTone, pageNavigation, releaseTone, usePages } from "../../state/pages/store";
import { display } from "../../state/search/omnibox";
import { launchArguments } from "../../state/app/launchFlags";
import type { BrowserTab } from "../../state/tabs/tabModels";
import { currentTabs } from "../../state/tabs/store";
import { findTab } from "../../state/tabs/tabsState";
import { noteWarmDecoded, useWarmPicture, warmDecoded } from "../../state/tabs/warmPictures";
import { TabFace, tabFill, usePageTheme, useTheme } from "../ui";
import { tabSwitchCuts } from "../../state/browse/tabSwitch";
import { pageReportsDrawn } from "@ardia/phone-native";
import { PageLoadingPlaceholder } from "./PageLoadingPlaceholder";
import { pageWords } from "../../lib/sharedWords";
import { destination, destinationCovers, destinationFaceShows } from "../../state/browse/destination";
import { pageBarShown } from "../../state/browse/deckPull";
import { UiFrameMark, uiFrameMarkStyle } from "../ui/UiFrameMark";

export type CoverFace = { kind: "card"; picture: string | null; title: string; host: string; cardWidth: number | null } | { kind: "placeholder" };

export type OpeningCard = { cardWidth: number | null };

export function coverFace(tab: Pick<BrowserTab, "title" | "url">, picture: string | null, card: OpeningCard | null, identified = false): CoverFace {
  if (!picture && !card && !identified) return { kind: "placeholder" };
  const host = display(tab.url).host;
  return { kind: "card", picture, title: tab.title || host || pageWords.untitledTab, host, cardWidth: card?.cardWidth ?? null };
}

const openingCardOf = (id: string): OpeningCard | null => {
  const { opening, openingCardWidth } = useBrowse.getState();
  if (opening === id) return { cardWidth: openingCardWidth };
  const cut = takeCutCardWidth(id);
  return cut === null ? null : { cardWidth: cut };
};

type Box = { width: number; height: number };

const WAITS_FOR_PAINT = Platform.OS === "ios";


function AtCardScale({ cardWidth, box, children }: { cardWidth: number | null; box: Box; children: ReactNode }) {
  if (!cardWidth || box.width <= 0 || box.height <= 0) return children;
  const scale = box.width / cardWidth;
  return <View testID="pageCoverCardFace" style={[styles.cardFace, { width: cardWidth, height: box.height / scale, transform: [{ scale }] }]}>{children}</View>;
}

export const PageCover = memo(function PageCover({ tab }: { tab: BrowserTab }) {
  countRender("PageCover");
  const theme = usePageTheme();
  const tone = usePageTone(tab.id);
  const [frozen] = useState(() => launchArguments().loadFreeze !== null);
  const [picture] = useState(() => findTab(currentTabs(), tab.id)?.snapshotFileName ?? tab.snapshotFileName);
  const [needed] = useState(() => frozen || (!destinationCovers(tab.id) && pageCoverNeeded(pageNavigation(tab.id), Boolean(picture) && (WAITS_FOR_PAINT || !arrivalCovers(tab.id)))));
  const [atRest] = useState(() => pageAtRest(pageNavigation(tab.id)));
  const [cutsOnDraw] = useState(() => !WAITS_FOR_PAINT && tabSwitchCuts() && pageReportsDrawn());
  const waitsForPaint = WAITS_FOR_PAINT || cutsOnDraw;
  const [face] = useState(() => coverFace(tab, frozen ? null : picture, openingCardOf(tab.id), cutsOnDraw));
  const warm = useWarmPicture(findTab(currentTabs(), tab.id) ?? tab, Dimensions.get("window"), cutsOnDraw && face.kind === "card");
  const window = useWindowDimensions();
  const [box, setBox] = useState<Box>(() => ({ width: window.width, height: window.height }));
  const laidOut = ({ nativeEvent: { layout } }: LayoutChangeEvent) => setBox((was) => (was.width === layout.width && was.height === layout.height ? was : { width: layout.width, height: layout.height }));
  const [gone, setGone] = useState(!needed);
  const opacity = useSharedValue(needed ? 1 : 0);
  useEffect(() => {
    if (!needed || frozen) return;
    holdTone(tab.id);
    return () => releaseTone(tab.id);
  }, []);
  useEffect(() => {
    if (!needed || frozen) return;
    let fading = false;
    let sawLoading = false;
    let deadline: ReturnType<typeof setTimeout> | null = null;
    let settle: ReturnType<typeof setTimeout> | null = null;
    let paintDeadline: ReturnType<typeof setTimeout> | null = null;
    let paintDeadlineFor: string | null = null;
    const fade = () => {
      if (fading) return;
      fading = true;
      opacity.value = withTiming(0, { duration: PAGE_COVER.fadeMs }, (finished) => {
        if (finished) runOnJS(coverGone)(tab.id);
      });
    };
    const cut = () => {
      if (fading) return;
      fading = true;
      opacity.value = 0;
      coverGone(tab.id);
    };
    const stopPaintDeadline = () => {
      if (paintDeadline) clearTimeout(paintDeadline);
      paintDeadline = null;
      paintDeadlineFor = null;
    };
    const stopSettle = () => {
      if (settle) clearTimeout(settle);
      settle = null;
    };
    const shownAloneNow = () => useBrowse.getState().surface === "browsing";
    const fadeIfShownAlone = () => {
      if (!shownAloneNow()) return;
      if (cutsOnDraw) cut();
      else fade();
    };
    const check = () => {
      if (fading) return;
      const shownAlone = useBrowse.getState().surface === "browsing";
      if (shownAlone && !deadline && !cutsOnDraw) deadline = setTimeout(fade, PAGE_COVER.deadlineMs);
      if (!shownAlone && deadline) {
        clearTimeout(deadline);
        deadline = null;
      }
      const page = pageNavigation(tab.id);
      if (!page?.isLive) return;
      if (waitsForPaint && shownAlone && documentWasDrawn(tab.id) && !(cutsOnDraw && page.isLoading)) {
        if (cutsOnDraw || (atRest && !sawLoading)) cut();
        else fade();
        return;
      }
      if (page.isLoading) {
        stopPaintDeadline();
        sawLoading = true;
        stopSettle();
        return;
      }
      if (!shownAlone) {
        stopPaintDeadline();
        stopSettle();
        return;
      }
      if (waitsForPaint) {
        const shownDocument = `${page.document ?? ""}:${page.url ?? ""}`;
        if (paintDeadlineFor !== shownDocument) {
          stopPaintDeadline();
          paintDeadlineFor = shownDocument;
          paintDeadline = setTimeout(() => {
            paintDeadline = null;
            paintDeadlineFor = null;
            if (cutsOnDraw) return;
            fadeIfShownAlone();
          }, PAGE_COVER.paintDeadlineMs);
        }
        return;
      }
      if (sawLoading) {
        fade();
        return;
      }
      if (!settle)
        settle = setTimeout(() => {
          settle = null;
          fadeIfShownAlone();
        }, PAGE_COVER.settleMs);
    };
    const stopDrawn = waitsForPaint ? listenForPageDrawn(tab.id, check) : null;
    check();
    const pages = usePages.subscribe(check);
    const browse = useBrowse.subscribe(check);
    return () => {
      pages();
      browse();
      stopDrawn?.();
      if (deadline) clearTimeout(deadline);
      stopSettle();
      stopPaintDeadline();
    };
  }, []);
  const coverGone = (id: string) => {
    releaseTone(id);
    setGone(true);
  };
  const style = useAnimatedStyle(() => ({ opacity: opacity.value }));
  if (gone) return null;
  const spoken = face.kind === "placeholder" && Platform.OS === "ios";
  return (
    <Animated.View
      testID="pageCover"
      needsOffscreenAlphaCompositing
      pointerEvents={WAITS_FOR_PAINT && !warm ? "auto" : "none"}
      collapsable={false}
      importantForAccessibility={"no-hide-descendants"}
      accessibilityElementsHidden={!spoken}
      onLayout={face.kind === "card" && face.cardWidth ? laidOut : undefined}
      style={[StyleSheet.absoluteFill, { backgroundColor: theme.canvas }, style]}
    >
      {warm ? (
        <Image testID="pageCoverWarmPicture" source={{ uri: warm.uri }} fadeDuration={0} style={[styles.warm, { left: warm.frame.x, top: warm.frame.y, width: warm.frame.width, height: warm.frame.height }]} />
      ) : face.kind === "card" && (!cutsOnDraw || face.picture !== null) ? (
        <AtCardScale cardWidth={face.cardWidth} box={box}>
          <TabFace tab={{ ...tab, snapshotFileName: face.picture }} title={face.title} host={face.host} tone={tone?.top ?? null} roles={theme} paintedAs={`cover:${tab.id}`} />
        </AtCardScale>
      ) : (
        <PageLoadingPlaceholder tab={tab} />
      )}
    </Animated.View>
  );
});

type DestinationFaceProps = { tab: BrowserTab; cover: string | undefined; cardWidth: number | null; statusHeight: number; statusOver: boolean };

export const DestinationFace = memo(function DestinationFace({ tab, cover, cardWidth, statusHeight, statusOver }: DestinationFaceProps) {
  const theme = usePageTheme();
  const deckTheme = useTheme();
  const tone = usePageTone(tab.id);
  const viewport = useWindowDimensions();
  const android = Platform.OS === "android";
  const warm = useWarmPicture(tab, viewport, true);
  const fallbackUri = !warm && android ? tab.snapshotFileName : null;
  const pictureUri = warm?.uri ?? fallbackUri;
  const [decoded, setDecoded] = useState<string | null>(() => (!android && pictureUri && warmDecoded(tab.id, pictureUri) ? pictureUri : null));
  const [heldFace, setHeldFace] = useState<{ cover: string; tab: BrowserTab; top: string | null } | null>(null);
  const arrived = android && cover !== undefined;
  if (arrived && heldFace?.cover !== cover) setHeldFace({ cover, tab, top: tone?.top ?? null });
  else if (!arrived && heldFace !== null) setHeldFace(null);
  const faceTab = heldFace?.tab ?? tab;
  const top = heldFace ? heldFace.top : (tone?.top ?? null);
  const shown = display(faceTab.url);
  const id = tab.id;
  const pictured = pictureUri !== null && (decoded === pictureUri || (!android && warmDecoded(id, pictureUri)));
  const standsIn = !android || arrived;
  const showingTitle = standsIn && (!android || !pictured);
  const titleFill = android && showingTitle ? tabFill(faceTab, top, deckTheme) : null;
  const face = useAnimatedStyle(() => {
    const lifted = destination.id.value;
    const bar = pageBarShown.value;
    return { opacity: destinationFaceShows(id, lifted, bar) ? 1 : 0 };
  }, [id]);
  const faceMark = useAnimatedStyle(() => {
    const lifted = destination.id.value;
    const bar = pageBarShown.value;
    return { opacity: destinationFaceShows(id, lifted, bar) ? 1 : 0 };
  }, [id]);
  const barMark = useAnimatedStyle(() => {
    const lifted = destination.id.value;
    const bar = pageBarShown.value;
    return { opacity: destinationFaceShows(id, lifted, bar) ? 1 : 0 };
  }, [id]);
  const touches = useAnimatedProps<{ pointerEvents: "auto" | "none" }>(() => {
    const lifted = destination.id.value;
    const bar = pageBarShown.value;
    return { pointerEvents: !android && destinationFaceShows(id, lifted, bar) ? "auto" : "none" };
  }, [id, android]);
  const pictureDecoded = (uri: string) => {
    noteWarmDecoded(id, uri);
    setDecoded(uri);
  };
  return (
    <Animated.View testID="destinationFace" nativeID={cover} collapsable={false} importantForAccessibility="no-hide-descendants" accessibilityElementsHidden style={[StyleSheet.absoluteFill, { backgroundColor: theme.canvas }, android ? { opacity: arrived ? 1 : 0 } : face]} animatedProps={touches}>
      {statusOver ? null : <View style={{ height: statusHeight, backgroundColor: top ?? theme.canvas }} />}
      {showingTitle ? <View testID="destinationTitle" style={styles.body}>
        <AtCardScale cardWidth={android ? cardWidth : null} box={{ width: viewport.width, height: viewport.height - (statusOver ? 0 : statusHeight) }}>
          <TabFace tab={{ ...faceTab, snapshotFileName: null }} title={faceTab.title || shown.host || pageWords.untitledTab} host={shown.host} tone={top} roles={android ? deckTheme : theme} paintedAs={`destination:${id}`} />
        </AtCardScale>
      </View> : null}
      {warm ? (
        <Image testID="destinationPicture" source={{ uri: warm.uri }} resizeMethod="scale" fadeDuration={0} onLoad={() => pictureDecoded(warm.uri)} style={[styles.warm, { left: warm.frame.x, top: warm.frame.y, width: warm.frame.width, height: warm.frame.height, opacity: pictured ? 1 : 0 }]} />
      ) : fallbackUri ? (
        <Image testID="destinationPicture" source={{ uri: fallbackUri }} resizeMethod="scale" resizeMode="cover" fadeDuration={0} onLoad={() => pictureDecoded(fallbackUri)} style={[StyleSheet.absoluteFill, { opacity: pictured ? 1 : 0 }]} />
      ) : null}
      {statusOver ? <View style={[styles.statusOver, { height: statusHeight, backgroundColor: titleFill ?? top ?? theme.pageSurface }]} /> : null}
      <UiFrameMark testID="destinationFaceMark" style={[uiFrameMarkStyle, faceMark]} markWhenShown={`dest-face:${id}`} />
      <UiFrameMark testID="destinationBarMark" style={[uiFrameMarkStyle, barMark]} markWhenShown={`dest-bar:${id}`} />
    </Animated.View>
  );
});

const styles = StyleSheet.create({ body: { flex: 1 }, statusOver: { position: "absolute", left: 0, right: 0, top: 0 }, cardFace: { position: "absolute", left: 0, top: 0, transformOrigin: "left top" }, warm: { position: "absolute" } });
