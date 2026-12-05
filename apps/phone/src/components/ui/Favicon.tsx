import { favicons } from "@ardia/phone-native";
import { requireOptionalNativeModule } from "expo-modules-core";
import { createContext, memo, useContext, useEffect, useMemo, useState } from "react";
import { Image, Platform, StyleSheet, Text, View } from "react-native";
import { FAVICON_USER_AGENT, faviconCandidates, firstUsable, monogram, type FaviconBacking, type FaviconLookResult } from "../../lib/favicon";
import { linearGradientCss } from "../../lib/gradient";
import { countUsage } from "../../state/telemetry/telemetry";
import { Symbol } from "./Symbol";
import { useTheme } from "./theme";
import { faviconInk, faviconLayout, smoothCorners } from "./tokens";

const failedIcons = new Set<string>();
const settledAnswers = new Map<string, Chosen>();
const looks = new Map<string, Promise<FaviconLookResult>>();
const readsLooks = requireOptionalNativeModule("ArdiaPhoneFavicons") !== null;
const REMEMBERED = 400;

function remember<V>(map: Map<string, V>, key: string, value: V) {
  map.set(key, value);
  if (map.size > REMEMBERED) map.delete(map.keys().next().value!);
}

function lookOf(url: string, dark: boolean): Promise<FaviconLookResult> {
  const key = `${dark ? "d" : "l"}|${url}`;
  let found = looks.get(key);
  if (!found) {
    found = favicons.look(url, dark).catch(() => null);
    remember(looks, key, found);
  }
  return found;
}

export const FaviconLoading = createContext(true);

type Props = { iconUrl: string | null; pageUrl: string | null; size: number };

type Chosen = { url: string; backing: FaviconBacking; image: string | null } | "none" | null;

export const Favicon = memo(function Favicon({ iconUrl, pageUrl, size }: Props) {
  const dark = useTheme().dark;
  const loads = useContext(FaviconLoading);
  const [failures, setFailures] = useState(0);
  const candidates = useMemo(() => faviconCandidates(iconUrl, pageUrl).filter((url) => !failedIcons.has(url)), [iconUrl, pageUrl, failures]);
  const asked = `${dark ? "d" : "l"}|${candidates.join(" ")}`;
  const [answer, setAnswer] = useState<{ asked: string; chosen: Chosen }>({ asked: "", chosen: null });
  const chosen = answer.asked === asked ? answer.chosen : (settledAnswers.get(asked) ?? null);
  useEffect(() => {
    const settled = settledAnswers.get(asked);
    if (settled !== undefined) {
      if (settled !== chosen) setAnswer({ asked, chosen: settled });
      return;
    }
    if (!loads) return;
    if (!readsLooks) {
      const chosen: Chosen = candidates[0] && Platform.OS !== "android" ? { url: candidates[0], backing: null, image: null } : "none";
      remember(settledAnswers, asked, chosen);
      setAnswer({ asked, chosen });
      return;
    }
    let live = true;
    const checkedLook = (url: string) => lookOf(url, dark).then((look) => (look?.image ? look : null));
    void firstUsable(candidates, checkedLook, () => live).then((found) => {
      if (!live) return;
      const chosen: Chosen = found ?? "none";
      remember(settledAnswers, asked, chosen);
      setAnswer({ asked, chosen });
    });
    return () => {
      live = false;
    };
  }, [asked, loads]);
  const corner = size * faviconLayout.cornerShare;
  if (!chosen || chosen === "none") return <MonogramTile pageUrl={pageUrl} size={size} corner={corner} />;
  return (
    <SiteIcon
      key={chosen.url}
      chosen={chosen}
      loads={loads}
      pageUrl={pageUrl}
      size={size}
      corner={corner}
      onFailed={() => {
        failedIcons.add(chosen.url);
        setFailures((count) => count + 1);
      }}
    />
  );
});

type SiteIconProps = { chosen: Exclude<Chosen, "none" | null>; loads: boolean; pageUrl: string | null; size: number; corner: number; onFailed: () => void };

function SiteIcon({ chosen, loads, pageUrl, size, corner, onFailed }: SiteIconProps) {
  const [mountedInStandby] = useState(!loads);
  const [missedCache, setMissedCache] = useState(false);
  const [fetchedAfterMiss, setFetchedAfterMiss] = useState(false);
  const cacheOnly = !chosen.image && mountedInStandby && !missedCache;
  const coveredByMonogram = missedCache && !fetchedAfterMiss;
  const missCache = () => {
    countUsage("standby_icons_uncached");
    setMissedCache(true);
  };
  const plate = chosen.backing ? (chosen.backing === "light" ? faviconInk.lightPlate : faviconInk.darkPlate) : null;
  const inset = plate ? size * faviconLayout.plateInset : 0;
  return (
    <View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={[styles.icon, { width: size, height: size, borderRadius: corner, backgroundColor: plate ?? undefined, padding: inset }]}
    >
      {coveredByMonogram && !loads ? null : (
        <Image
          key={cacheOnly ? "cached" : "fetched"}
          source={
            chosen.image
              ? { uri: chosen.image }
              : { uri: chosen.url, headers: { "User-Agent": FAVICON_USER_AGENT, Accept: "image/*" }, cache: cacheOnly ? "only-if-cached" : undefined }
          }
          onError={cacheOnly ? missCache : onFailed}
          onLoad={coveredByMonogram ? () => setFetchedAfterMiss(true) : undefined}
          fadeDuration={mountedInStandby ? 0 : undefined}
          style={styles.fill}
          resizeMode="contain"
          resizeMethod="resize"
        />
      )}
      {coveredByMonogram ? (
        <View style={StyleSheet.absoluteFill}>
          <MonogramTile pageUrl={pageUrl} size={size} corner={corner} />
        </View>
      ) : null}
    </View>
  );
}

function MonogramTile({ pageUrl, size, corner }: { pageUrl: string | null; size: number; corner: number }) {
  const tile = useMemo(() => monogram(pageUrl), [pageUrl]);
  return (
    <View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={[styles.tile, { width: size, height: size, borderRadius: corner, experimental_backgroundImage: linearGradientCss(tile.colors, false, size, size) }]}
    >
      {tile.letter ? (
        <Text allowFontScaling={false} style={[styles.letter, { fontSize: size * faviconLayout.letterShare, lineHeight: size * faviconLayout.letterShare * faviconLayout.letterLine }]}>
          {tile.letter}
        </Text>
      ) : (
        <Symbol name="globe" size={size * faviconLayout.globeShare} color={faviconInk.letter} />
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  icon: { overflow: "hidden", ...smoothCorners },
  fill: { flex: 1 },
  tile: { overflow: "hidden", alignItems: "center", justifyContent: "center", ...smoothCorners },
  letter: { color: faviconInk.letter, fontWeight: "600", textAlign: "center", includeFontPadding: false },
});
