import type { PlatformOSType } from "react-native";

export function navRowAccessibility(label: string, value: string | undefined, platform: PlatformOSType) {
  if (platform === "android") {
    return { accessibilityLabel: value ? `${label}, ${value}` : label, accessibilityValue: undefined };
  }
  return { accessibilityLabel: label, accessibilityValue: value ? { text: value } : undefined };
}
