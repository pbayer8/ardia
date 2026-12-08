import { createElement, type ComponentType } from "react";
import { requireNativeViewManager, requireOptionalNativeModule } from "expo-modules-core";
import { Platform, View, type NativeSyntheticEvent, type ViewProps } from "react-native";
import type { MaterialRole } from "./material";

export type MaterialMenuAppearance = { dark?: boolean; scheme?: Partial<Record<MaterialRole, string>> };

export type MaterialMenuItem =
  | { kind: "divider" }
  | { kind: "heading"; label: string }
  | {
      kind: "action";
      id: string;
      label: string;
      iconViewBox?: string;
      iconPaths?: string[];
      systemImage?: string;
      destructive?: boolean;
      checked?: boolean;
      disabled?: boolean;
      dot?: boolean;
    }
  | {
      kind: "submenu";
      id: string;
      label: string;
      iconViewBox?: string;
      iconPaths?: string[];
      systemImage?: string;
      disabled?: boolean;
      children: MaterialMenuItem[];
    };

export type MaterialMenuProps = ViewProps & {
  expanded: boolean;
  preferAbove?: boolean;
  items: MaterialMenuItem[];
  appearance?: MaterialMenuAppearance;
  onSelect: (id: string) => void;
  onDismiss: () => void;
};

type NativeMaterialModule = { hasMenu?: boolean };

type NativeProps = Omit<MaterialMenuProps, "onSelect" | "onDismiss"> & {
  onItemSelect: (event: NativeSyntheticEvent<{ id: string }>) => void;
  onDismiss: () => void;
};

const native = Platform.OS === "android" ? requireOptionalNativeModule<NativeMaterialModule>("ArdiaPhoneMaterial") : null;
const hasNative = Platform.OS === "android" && native?.hasMenu === true;

let nativeView: ComponentType<NativeProps> | undefined;
const view = () => (nativeView ??= requireNativeViewManager<NativeProps>("ArdiaPhoneMaterial", "MaterialMenu"));

export const materialMenuIsNative = () => hasNative;

export function MaterialMenuView({ onSelect, onDismiss, preferAbove = false, ...rest }: MaterialMenuProps) {
  if (!hasNative) return createElement(View, rest);
  return createElement(view(), {
    ...rest,
    preferAbove,
    onItemSelect: (event: NativeSyntheticEvent<{ id: string }>) => onSelect(event.nativeEvent.id),
    onDismiss: () => onDismiss(),
  });
}
