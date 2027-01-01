# Why Analyze works across a roll

A night scene and a sunlit landscape shouldn’t come out equally bright just because they occupy different frames. Analyze estimates a common starting grade. It relies on the film and scanning conditions being consistent: changing the backlight or the camera exposure halfway through can look like a change in the photographs themselves.

Clear film between pictures tells us how much light the [film base](processing.md#film-base-and-nominal-exposure) transmits. If there isn’t enough clear film, the deepest picture shadows give us an estimate. They can still contain an image, so a pick on a clear rebate can be more reliable.

Uneven lighting can make a picture shadow transmit more light than the clear rebate. Raising the reference can recover detail there, but it also lifts blacks across the roll. On colour film, a strongly coloured subject can exceed the reference in one camera channel. Analyze looks for support from at least two film records in the same place before raising the reference.

For colour negatives, the range of densities and the way the channels vary together help estimate [Gamma Balance](processing.md#curve-balance-is-not-white-balance). Looking at variation *within* pictures keeps the difference between, say, a blue seascape and a red brick wall from being mistaken for a property of the film.

## White balance and exposure

The [white balance model](../crates/core/model/photo/PROVENANCE.md) learned from digital photographs, not preferred film grades. It helps estimate a shared cast across the pictures. Without a usable prediction, Analyze falls back to assuming a neutral average. That can remove colour you meant to keep, especially on a roll shot under the same distinctive light.

Exposure starts from the median brightness of each picture, then the median across pictures. A frame with more visible film gets no more say than a smaller one. The resulting adjustment applies to the whole roll, leaving the differences between frames for you to judge.
