# Independent reference. Calculate exact products before division, sort
# doubled deviations from the median, and keep the complete output in order.
$rates = @(1,3,7,10000000,9223372037L,9223372038L,100000000003L,[long]::MaxValue)
foreach ($rate in $rates) {
    $hz = [bigint]$rate
    foreach ($delta in @(0,1,($hz / 3),($hz / 2),($hz - 1),$hz)) {
        $ns = [bigint]$delta * 1000000000 / $hz
        "tick $hz $delta $ns"
    }
}
for ($n = 0; $n -lt 625; $n++) {
    $digits = [int[]]::new(4)
    $value = $n
    for ($i = 0; $i -lt 4; $i++) {
        $digits[$i] = $value % 5 - 2
        $value = [Math]::Floor($value / 5)
    }
    foreach ($length in 3,4) {
        if ($length -eq 3 -and $n -ge 125) { continue }
        $items = [int[]]$digits[0..($length - 1)]
        [Array]::Sort($items)
        $sum = 0
        $median = $items[1] + $items[$length - 2]
        for ($i = 0; $i -lt $length; $i++) {
            $sum += $items[$i]
            $items[$i] = [Math]::Abs(2 * $items[$i] - $median)
        }
        [Array]::Sort($items)
        $mad = ($items[1] + $items[$length - 2]) / 2
        "sample $n $length $sum $median $mad"
    }
}
