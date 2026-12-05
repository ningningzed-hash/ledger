//! 纯函数技术指标计算(SMA / EMA / RSI / 布林带 / 动量),无外部状态,易于单测。

/// 简单移动平均(SMA)。索引 < period - 1 时返回 None。
pub fn sma(values: &[f64], period: usize) -> Vec<Option<f64>> {
    if period == 0 || values.is_empty() {
        return vec![None; values.len()];
    }
    let mut out = vec![None; values.len()];
    let mut sum = 0.0;
    for i in 0..values.len() {
        sum += values[i];
        if i >= period {
            sum -= values[i - period];
        }
        if i + 1 >= period {
            out[i] = Some(sum / period as f64);
        }
    }
    out
}

/// 指数移动平均(EMA),以首个 period 窗口的 SMA 作为种子。
pub fn ema(values: &[f64], period: usize) -> Vec<Option<f64>> {
    if period == 0 || values.len() < period {
        return vec![None; values.len()];
    }
    let mut out = vec![None; values.len()];
    let alpha = 2.0 / (period as f64 + 1.0);
    let seed: f64 = values[..period].iter().sum::<f64>() / period as f64;
    out[period - 1] = Some(seed);
    let mut prev = seed;
    for i in period..values.len() {
        let cur = alpha * values[i] + (1.0 - alpha) * prev;
        out[i] = Some(cur);
        prev = cur;
    }
    out
}

/// 相对强弱指标(Wilder RSI,范围 0..=100)。平盘或零下跌时不产生 NaN。
pub fn rsi(closes: &[f64], period: usize) -> Vec<Option<f64>> {
    if period == 0 || closes.len() <= period {
        return vec![None; closes.len()];
    }
    let mut out = vec![None; closes.len()];
    let mut avg_gain = 0.0;
    let mut avg_loss = 0.0;
    for i in 1..=period {
        let diff = closes[i] - closes[i - 1];
        if diff > 0.0 {
            avg_gain += diff;
        } else {
            avg_loss += -diff;
        }
    }
    avg_gain /= period as f64;
    avg_loss /= period as f64;
    out[period] = Some(rsi_value(avg_gain, avg_loss));
    let p = period as f64;
    for i in (period + 1)..closes.len() {
        let diff = closes[i] - closes[i - 1];
        let gain = diff.max(0.0);
        let loss = (-diff).max(0.0);
        avg_gain = (avg_gain * (p - 1.0) + gain) / p;
        avg_loss = (avg_loss * (p - 1.0) + loss) / p;
        out[i] = Some(rsi_value(avg_gain, avg_loss));
    }
    out
}

fn rsi_value(avg_gain: f64, avg_loss: f64) -> f64 {
    if avg_gain == 0.0 && avg_loss == 0.0 {
        return 50.0;
    }
    if avg_loss <= 1e-12 {
        return 100.0;
    }
    let rs = avg_gain / avg_loss;
    100.0 - 100.0 / (1.0 + rs)
}

/// 布林带:(下轨, 中轨, 上轨)。零波动时下/中/上三轨重合,不产生 NaN。
pub fn bollinger_bands(closes: &[f64], period: usize, k: f64) -> Vec<Option<(f64, f64, f64)>> {
    if period == 0 || closes.len() < period || !k.is_finite() || k <= 0.0 {
        return vec![None; closes.len()];
    }
    let mut out = vec![None; closes.len()];
    for i in (period - 1)..closes.len() {
        let win = &closes[(i + 1 - period)..=i];
        let mean = win.iter().sum::<f64>() / period as f64;
        let var = win.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / period as f64;
        let std = var.max(0.0).sqrt();
        out[i] = Some((mean - k * std, mean, mean + k * std));
    }
    out
}

/// N 日动量收益率:(close[i] / close[i - lookback]) - 1。
pub fn momentum_return(closes: &[f64], lookback: usize) -> Vec<Option<f64>> {
    if lookback == 0 || closes.len() <= lookback {
        return vec![None; closes.len()];
    }
    let mut out = vec![None; closes.len()];
    for i in lookback..closes.len() {
        let base = closes[i - lookback];
        if base > 0.0 && closes[i].is_finite() {
            out[i] = Some(closes[i] / base - 1.0);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sma_and_ema_match_manual_values() {
        let v = [10.0, 12.0, 14.0, 16.0, 18.0];
        let s = sma(&v, 3);
        assert_eq!(s[0], None);
        assert_eq!(s[1], None);
        assert!((s[2].unwrap() - 12.0).abs() < 1e-9);
        assert!((s[3].unwrap() - 14.0).abs() < 1e-9);
        assert!((s[4].unwrap() - 16.0).abs() < 1e-9);

        let e = ema(&v, 3);
        assert_eq!(e[1], None);
        assert!((e[2].unwrap() - 12.0).abs() < 1e-9);
        // alpha = 2/(3+1) = 0.5 -> 0.5*16 + 0.5*12 = 14.0 -> 0.5*18 + 0.5*14 = 16.0
        assert!((e[3].unwrap() - 14.0).abs() < 1e-9);
        assert!((e[4].unwrap() - 16.0).abs() < 1e-9);
    }

    #[test]
    fn rsi_handles_flat_rising_and_falling() {
        let flat = [10.0; 10];
        let r_flat = rsi(&flat, 3);
        assert_eq!(r_flat[2], None);
        assert_eq!(r_flat[3], Some(50.0));
        assert!(r_flat.iter().flatten().all(|x| x.is_finite()));

        let up = [10.0, 11.0, 12.0, 13.0, 14.0];
        assert_eq!(rsi(&up, 3)[4], Some(100.0));

        let down = [14.0, 13.0, 12.0, 11.0, 10.0];
        assert!((rsi(&down, 3)[4].unwrap() - 0.0).abs() < 1e-9);
    }

    #[test]
    fn bollinger_and_momentum_handle_edges() {
        let flat = [5.0; 5];
        let bb = bollinger_bands(&flat, 3, 2.0);
        assert_eq!(bb[1], None);
        assert_eq!(bb[2], Some((5.0, 5.0, 5.0)));

        let v = [10.0, 12.0, 15.0];
        let m = momentum_return(&v, 2);
        assert_eq!(m[0], None);
        assert_eq!(m[1], None);
        assert!((m[2].unwrap() - 0.5).abs() < 1e-9);
    }
}
