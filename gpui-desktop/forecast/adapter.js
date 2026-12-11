// These values come only from the shared Rust backend's scoped, sanitized output.
globalThis.computeForecast = (raw, mode, now) => {
  const snapshot = JSON.parse(raw);
  const data = snapshot.providers?.codex?.data;
  if (!Array.isArray(data?.windows)) return [];
  const planType = typeof data.planType === 'string' && /^[a-z0-9_-]{1,32}$/i.test(data.planType)
    ? data.planType : null;
  const samples = QuotaForecast.limitSamples((snapshot.history || []).flatMap(row =>
    QuotaForecast.samplesFrom(row).map(sample =>
      row.data?.shortCapped === true && sample.periodMs === QuotaForecast.WEEK_MS
        ? {...sample, shortCapped: true} : sample)));
  samples.sort((a, b) => a.t - b.t);
  return data.windows.flatMap(win => {
    if (!win?.id || !Number.isSafeInteger(win.resetAt) ||
        !Number.isSafeInteger(win.periodMs) || win.periodMs <= 0 ||
        win.periodMs > QuotaForecast.WEEK_MS) return [];
    const series = QuotaForecast.buildSeries(samples, win, mode === 'simple', { mode, planType });
    const remaining = series.balance.at(-1)?.at(-1)?.[1];
    const guide = mode !== 'off' && now >= series.start && now < series.end && Number.isFinite(remaining)
      ? QuotaFormat.predictedRates(series.rateProfile, now, series.end, remaining) : [];
    const total = guide.reduce((sum, p, i) => i > 0
      ? sum + (guide[i - 1][1] + p[1]) * (p[0] - guide[i - 1][0]) / 7200000 : sum, 0);
    const max = Math.max(1, ...guide.map(p => Math.ceil(p[1])),
      series.rate.reduce((m, run) => run.reduce((n, p) => Math.max(n, Math.ceil(p[1])), m), 1));
    const normalized = run => run.map(([t, y]) => [(t - series.start) / win.periodMs, y / max]);
    return [{ id: win.id, reset_at: win.resetAt, max, total, rates: series.rate.map(normalized), guide: normalized(guide) }];
  });
};
