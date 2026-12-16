# From a reference picture

1. Look at the picture yourself and write down proportions: total height, then where each part begins and ends as a share of that height, and its width.
2. Ask for one real size if it matters. Otherwise take a common one.
3. Build the outline first: one `lathe`, `loft` or `blend` per main part, without details.
4. Call `compare` with `reference` and the straight `angle` that matches the picture. It lays both outlines over each other at the same height.
   - `overlap` is 1 for identical outlines. Below 0.9 a difference is easy to see.
   - `bands_top_to_bottom` shows the width of the reference and of the model in ten bands. Change the profile where they differ most.
   - Red is model only, blue is picture only.
5. Two or three rounds are enough. Then add details, materials and colours, and compare by eye with `view`.

`compare` finds the subject by its difference from the border of the picture, or by transparency. A busy background spoils the numbers; trust your eyes then. A photo has perspective, so its outline never matches a straight view completely.
