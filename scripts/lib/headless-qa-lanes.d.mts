// Type declarations for the headless QA lane registry helper so TypeScript test
// files can import it without an implicit-any error.
export const COVERED_BY_ALL: readonly string[];
export const PR_CI_SCENARIOS: readonly string[];
export const NIGHTLY_SCENARIOS: readonly string[];
export const EXCLUDED_SCENARIOS: Readonly<Record<string, string>>;
export const SERVER_EXCLUDED_SCENARIOS: Readonly<
  Record<string, Readonly<Record<string, string>>>
>;
export const SCENARIO_TIMEOUT_MS: number;
export const AGGREGATE_TIMEOUT_MS: number;
export type ScenarioCoverageRole = "SdkSuite" | "SdkSuiteRequiringCore" | "CoreOnly";
export function registeredScenarios(registrySource: string): string[];
export function scenarioCoverage(registrySource: string): Map<string, ScenarioCoverageRole>;
export function sdkSkippedScenarios(registrySource: string): string[];
export function coreRequiredScenarios(registrySource: string): string[];
export function laneCoverageViolations(
  registered: readonly string[],
  lanes?: {
    coveredByAll?: readonly string[];
    prCi?: readonly string[];
    nightly?: readonly string[];
    excluded?: Readonly<Record<string, string>>;
    serverExcluded?: Readonly<Record<string, Readonly<Record<string, string>>>>;
  }
): string[];
export function scenarioPlan(
  laneScenarios: readonly string[],
  server: string,
  serverExcluded?: Readonly<Record<string, Readonly<Record<string, string>>>>
): {
  run: string[];
  skipped: ReadonlyArray<{ scenario: string; reason: string }>;
};
