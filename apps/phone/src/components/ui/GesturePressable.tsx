import { useCallback, useRef, type Ref } from "react";
import { Platform, type AccessibilityActionEvent, type ViewInstance } from "react-native";
import { Pressable, type PressableEvent, type PressableProps } from "react-native-gesture-handler";

export type GesturePressableProps = Omit<PressableProps, "ref"> & { ref?: Ref<ViewInstance> };

const ACTIVATE = "activate";

function pressAtCenter(pageX: number, pageY: number, width: number, height: number): PressableEvent {
  const touch = { identifier: 0, locationX: width / 2, locationY: height / 2, pageX: pageX + width / 2, pageY: pageY + height / 2, target: 0, timestamp: 0 };
  return { nativeEvent: { ...touch, changedTouches: [], touches: [] } };
}

function useViewRef(ref: Ref<ViewInstance> | undefined) {
  const view = useRef<ViewInstance | null>(null);
  const keepView = useCallback(
    (node: ViewInstance | null) => {
      view.current = node;
      const callerCleanup = typeof ref === "function" ? ref(node) : undefined;
      if (ref && typeof ref !== "function") ref.current = node;
      return () => {
        view.current = null;
        if (typeof callerCleanup === "function") callerCleanup();
        else if (typeof ref === "function") ref(null);
        else if (ref) ref.current = null;
      };
    },
    [ref],
  );
  return { view, keepView };
}

export function GesturePressable({ ref, accessibilityActions, onAccessibilityAction, ...props }: GesturePressableProps) {
  const { view, keepView } = useViewRef(ref);
  const { onPress, disabled } = props;
  const ownsActivate = accessibilityActions?.some((action) => action.name === ACTIVATE) ?? false;
  if (Platform.OS !== "android" || !onPress || ownsActivate) {
    return <Pressable ref={ref} accessibilityActions={accessibilityActions} onAccessibilityAction={onAccessibilityAction} {...props} />;
  }
  const activate = () => {
    if (disabled) return;
    const target = view.current;
    if (!target) return onPress(pressAtCenter(0, 0, 0, 0));
    target.measure((_x, _y, width, height, pageX, pageY) => onPress(pressAtCenter(pageX, pageY, width, height)));
  };
  const onAction = (event: AccessibilityActionEvent) => (event.nativeEvent.actionName === ACTIVATE ? activate() : onAccessibilityAction?.(event));
  const actions = disabled ? accessibilityActions : [...(accessibilityActions ?? []), { name: ACTIVATE }];
  return <Pressable ref={keepView} accessibilityActions={actions} onAccessibilityAction={onAction} {...props} />;
}
