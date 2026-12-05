import { useCallback, useEffect, useState } from "react";
import * as api from "@/lib/api";
import type { CheckinConfig } from "@/lib/types";

interface KeepaliveStatus {
  config: CheckinConfig | null;
  startupEnabled: boolean | null;
  error: Error | null;
  setStartupEnabled: (enabled: boolean | null) => void;
  reload: () => Promise<void>;
}

export function useKeepaliveStatus(): KeepaliveStatus {
  const [config, setConfig] = useState<CheckinConfig | null>(null);
  const [startupEnabled, setStartupEnabled] = useState<boolean | null>(null);
  const [error, setError] = useState<Error | null>(null);

  const reload = useCallback(async () => {
    const [configResult, startupResult] = await Promise.allSettled([
      api.getAutoCheckinConfig(),
      api.isDesktop() || api.isDemoMode() ? api.getLaunchAtLoginEnabled() : Promise.resolve(null),
    ]);
    if (configResult.status === "fulfilled") setConfig(configResult.value);
    if (startupResult.status === "fulfilled") setStartupEnabled(startupResult.value);
    const failure =
      configResult.status === "rejected"
        ? configResult.reason
        : startupResult.status === "rejected"
          ? startupResult.reason
          : null;
    setError(failure instanceof Error ? failure : failure ? new Error(String(failure)) : null);
  }, []);

  useEffect(() => {
    function onConfigUpdated(event: Event) {
      setConfig((event as CustomEvent<CheckinConfig>).detail);
    }
    void reload();
    window.addEventListener(api.CHECKIN_CONFIG_UPDATED, onConfigUpdated);
    return () => window.removeEventListener(api.CHECKIN_CONFIG_UPDATED, onConfigUpdated);
  }, [reload]);

  return { config, startupEnabled, error, setStartupEnabled, reload };
}
