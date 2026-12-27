(() => {
  "use strict";

  const numberFormatter = new Intl.NumberFormat("zh-CN");
  const SPEED_ESTIMATE = Object.freeze({
    uplinkBitsPerSecond: 10_000_000,
    baselineFirstTokenMs: 1_669,
    baselineCompleteMs: 2_273,
    websocketFirstTokenSavedMs: 521,
    websocketCompleteSavedMs: 274,
  });

  const byteUnits = [
    { scale: 1_000_000_000, unit: "GB" },
    { scale: 1_000_000, unit: "MB" },
    { scale: 1_000, unit: "KB" },
    { scale: 1, unit: "B" },
  ];

  function byteUnit(bytes) {
    return byteUnits.find(({ scale }) => bytes >= scale) ?? byteUnits.at(-1);
  }

  function formatBytes(value) {
    const bytes = Number(value) || 0;
    const { scale, unit } = byteUnit(bytes);
    if (unit === "B") return `${numberFormatter.format(bytes)} B`;
    const size = bytes / scale;
    if (unit === "KB") return `${size.toFixed(Number.isInteger(size) ? 0 : 1)} KB`;
    return `${size.toFixed(2)} ${unit}`;
  }

  function scaledSize(bytes, scale) {
    const value = bytes / scale;
    if (value > 0 && value < 0.005) return "<0.01";
    return value.toFixed(scale === 1 ? 0 : 2);
  }

  function formatBytePair(before, after) {
    const largest = Math.max(before, after);
    if (!Number.isFinite(largest)) return "—";
    const { scale, unit } = byteUnit(largest);
    return `${scaledSize(before, scale)}→${scaledSize(after, scale)} ${unit}`;
  }

  function formatByteSavings(before, after) {
    const { scale, unit } = byteUnit(Math.max(before, after));
    const saved = before - after;
    const size = scaledSize(Math.abs(saved), scale);
    return `${saved < 0 ? "−" : ""}${size} ${unit}`;
  }

  function formatRate(rawValue, sentValue, { signed = false } = {}) {
    const raw = Number(rawValue) || 0;
    const sent = Number(sentValue) || 0;
    if (!raw) return "—";
    const rate = (1 - sent / raw) * 100;
    return `${(signed ? rate : Math.max(0, rate)).toFixed(1)}%`;
  }

  function formatDuration(value) {
    const milliseconds = Number(value);
    if (!Number.isFinite(milliseconds) || milliseconds < 0) return "—";
    if (milliseconds < 1_000) return `${Math.round(milliseconds)} ms`;
    return `${(milliseconds / 1_000).toFixed(1)} s`;
  }

  function formatClock(timestampMs) {
    return new Intl.DateTimeFormat("zh-CN", {
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hourCycle: "h23",
    }).format(new Date(Number(timestampMs) || 0));
  }

  function formatChartTime(timestampMs, rangeMinutes) {
    const options = { hour: "2-digit", minute: "2-digit", hourCycle: "h23" };
    if (rangeMinutes === 1) options.second = "2-digit";
    if (rangeMinutes === 1_440) {
      options.month = "numeric";
      options.day = "numeric";
    }
    return new Intl.DateTimeFormat("zh-CN", options)
      .format(new Date(Number(timestampMs) || 0))
      .replace(/\s+/g, " ");
  }

  function granularityLabel(bucketSeconds) {
    const seconds = Number(bucketSeconds) || 0;
    if (seconds < 60) return `每 ${seconds} 秒`;
    if (seconds < 3_600) return `每 ${seconds / 60} 分钟`;
    return `每 ${seconds / 3_600} 小时`;
  }

  function bucketTotals(bucket, transport, result) {
    return (bucket?.series ?? [])
      .filter((series) => (transport === "all" || series.transport === transport)
        && (result === "all" || series.result === result))
      .reduce((totals, series) => ({
        requests: totals.requests + (Number(series.requests) || 0),
        rawBytes: totals.rawBytes + (Number(series.rawBytes) || 0),
        sentBytes: totals.sentBytes + (Number(series.sentBytes) || 0),
      }), { requests: 0, rawBytes: 0, sentBytes: 0 });
  }

  function summarizeBuckets(buckets, transport, result) {
    return (buckets ?? []).reduce((totals, bucket) => {
      const current = bucketTotals(bucket, transport, result);
      return {
        requests: totals.requests + current.requests,
        rawBytes: totals.rawBytes + current.rawBytes,
        sentBytes: totals.sentBytes + current.sentBytes,
      };
    }, { requests: 0, rawBytes: 0, sentBytes: 0 });
  }

  function estimateSpeed(buckets, transport, result) {
    let requests = 0, rawBytes = 0, sentBytes = 0, websocketRequests = 0;
    for (const bucket of buckets ?? []) {
      for (const series of bucket?.series ?? []) {
        if ((transport !== "all" && series.transport !== transport)
          || (result !== "all" && series.result !== result)
          || !["success", "fallback"].includes(series.result)) continue;
        if (!(series.requests > 0) || ![series.requests, series.rawBytes, series.sentBytes]
          .every((value) => Number.isSafeInteger(value) && value >= 0)) continue;
        requests += series.requests;
        rawBytes += series.rawBytes;
        sentBytes += series.sentBytes;
        if (series.transport === "WS" && series.result === "success") websocketRequests += series.requests;
      }
    }
    if (!requests) return { requests: 0, firstPercent: 0, completePercent: 0 };

    const msPerByte = 8 * 1_000 / SPEED_ESTIMATE.uplinkBitsPerSecond;
    function reduction(baselineMs, websocketSavedMs) {
      const before = requests * baselineMs + rawBytes * msPerByte;
      const after = requests * baselineMs + sentBytes * msPerByte - websocketRequests * websocketSavedMs;
      return (before - after) / before * 100;
    }
    return {
      requests,
      firstPercent: reduction(SPEED_ESTIMATE.baselineFirstTokenMs, SPEED_ESTIMATE.websocketFirstTokenSavedMs),
      completePercent: reduction(SPEED_ESTIMATE.baselineCompleteMs, SPEED_ESTIMATE.websocketCompleteSavedMs),
    };
  }

  function formatSpeedGain(estimate) {
    if (!estimate?.requests) return "— / —";
    return `${estimate.firstPercent.toFixed(1)}% / ${estimate.completePercent.toFixed(1)}%`;
  }

  function selectWindow(windows, minutes) {
    return (windows ?? []).find((window) => Number(window.minutes) === Number(minutes)) ?? null;
  }

  window.TurboTelemetry = Object.freeze({
    bucketTotals,
    estimateSpeed,
    formatBytes,
    formatBytePair,
    formatByteSavings,
    formatChartTime,
    formatClock,
    formatDuration,
    formatRate,
    formatSpeedGain,
    granularityLabel,
    selectWindow,
    summarizeBuckets,
  });
})();
