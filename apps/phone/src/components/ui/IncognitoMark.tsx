import { useEffect } from "react";
import { processColor } from "react-native";
import Animated, { Easing, cancelAnimation, useAnimatedProps, useSharedValue, withTiming } from "react-native-reanimated";
import Svg, { ClipPath, Defs, Ellipse, G, Rect } from "react-native-svg";
import { useReduceMotion } from "./contrast";
import { incognitoEyeMotion } from "./motion";

const AnimatedRect = Animated.createAnimatedComponent(Rect);
const eyes = [30.6, 65.4];
const lidDrop = Easing.bezierFn(...incognitoEyeMotion.lidDropBezier);
const lidSettle = Easing.bezierFn(...incognitoEyeMotion.lidSettleBezier);
const dropFraction = incognitoEyeMotion.dropMs / incognitoEyeMotion.closeMs;
const dropped = incognitoEyeMotion.dropped;

function closeLids(progress: number) {
  "worklet";
  if (progress <= dropFraction) return dropped * lidDrop(progress / dropFraction);
  return dropped + (1 - dropped) * lidSettle((progress - dropFraction) / (1 - dropFraction));
}

const close = { duration: incognitoEyeMotion.closeMs, easing: closeLids };
const open = { duration: incognitoEyeMotion.openMs, easing: Easing.out(closeLids) };
const eyeShape = { cy: 48, rx: 11.25, ry: 22.05 };
const eyeStroke = 6.3;
const pupilOffset = 6.6;
const pupilSize = { rx: 7.2, ry: 7.2 };
const lidTravel = 34;
const lidTop = eyeShape.cy - eyeShape.ry - lidTravel;

export function IncognitoMark({ size, color, closed = true, testID = "incognitoStartMark" }: { size: number; color: string; closed?: boolean; testID?: string }) {
  const reduceMotion = useReduceMotion();
  const target = closed ? lidTravel : 0;
  const offset = useSharedValue(target);
  useEffect(() => {
    if (reduceMotion) {
      cancelAnimation(offset);
      offset.set(target);
    } else {
      offset.set(withTiming(target, closed ? close : open));
    }
  }, [closed, offset, reduceMotion, target]);
  const lidProps = useAnimatedProps(() => ({ y: lidTop + offset.get() }));

  const argb = processColor(color);
  const ink = typeof argb === "number" ? `#${(argb & 0xffffff).toString(16).padStart(6, "0")}` : color;
  const opacity = typeof argb === "number" ? (argb >>> 24) / 255 : 1;

  return (
    <Svg testID={testID} width={size} height={size} viewBox="0 0 96 96" pointerEvents="none" accessible={false} opacity={opacity} needsOffscreenAlphaCompositing>
      <Defs>
        {eyes.map((center) => (
          <ClipPath key={center} id={`incognito-eye-${center}`}>
            <Ellipse cx={center} {...eyeShape} />
          </ClipPath>
        ))}
      </Defs>
      {eyes.map((center) => (
        <G key={center}>
          <Ellipse cx={center - pupilOffset} cy={eyeShape.cy} {...pupilSize} fill={ink} />
          <G clipPath={`url(#incognito-eye-${center})`}>
            <AnimatedRect x={center - eyeShape.rx} width={2 * eyeShape.rx} height={lidTravel} fill={ink} animatedProps={lidProps} />
          </G>
          <Ellipse cx={center} {...eyeShape} fill="none" stroke={ink} strokeWidth={eyeStroke} />
        </G>
      ))}
    </Svg>
  );
}
