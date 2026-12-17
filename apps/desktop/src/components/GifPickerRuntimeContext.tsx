import { createContext, useContext } from "react";

import type { GifProviderKind, GifQueryKind } from "../domain/types";

export interface GifPickerRuntimeContextValue {
  setGifProviderApiKey: (provider: GifProviderKind, apiKey: string) => Promise<void>;
  clearGifProviderApiKey: (provider: GifProviderKind) => Promise<void>;
  queryGifPicker: (
    kind: GifQueryKind,
    query: string,
    offset: number,
    limit: number
  ) => Promise<void>;
  fetchRemoteGifMedia: (url: string) => Promise<void>;
  resetGifPickerSearch: () => Promise<void>;
  openGifSettings?: () => void;
}

const DEFAULT_GIF_PICKER_RUNTIME: GifPickerRuntimeContextValue = {
  setGifProviderApiKey: async () => undefined,
  clearGifProviderApiKey: async () => undefined,
  queryGifPicker: async () => undefined,
  fetchRemoteGifMedia: async () => undefined,
  resetGifPickerSearch: async () => undefined
};

export const GifPickerRuntimeContext = createContext<GifPickerRuntimeContextValue>(
  DEFAULT_GIF_PICKER_RUNTIME
);

export function useGifPickerRuntime(): GifPickerRuntimeContextValue {
  return useContext(GifPickerRuntimeContext);
}
