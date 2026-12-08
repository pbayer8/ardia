declare module "expo-modules-core" {
  export function requireOptionalNativeModule<ModuleType = unknown>(moduleName: string): ModuleType | null;
}
