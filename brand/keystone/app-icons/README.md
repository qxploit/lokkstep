# App icons and favicon

| Asset | Export and use |
| --- | --- |
| [macos.svg](macos.svg) | 1024 px rounded-square artwork for the desktop kit and previews. Use the square graphite field and centered amber symbol as separate layers when assembling a system-masked macOS icon. |
| [windows.svg](windows.svg) | Square 256 px tile master. Export square PNGs for the sizes declared by the app manifest. For a desktop ICO, include 16, 32, 48 and 256 px images. |
| [ios.svg](ios.svg) | Opaque 1024 px square master. Let the system apply the corner mask. For layered export, use the graphite as the background and the centered amber paths as the foreground. |
| [android-foreground.svg](android-foreground.svg) | Transparent 108 dp foreground. The visible joint sits within the centered 66 dp safe zone. |
| [android-background.svg](android-background.svg) | Full-bleed opaque 108 dp background. Use the same bounds when converting both SVG layers to Android resources. |
| [android-monochrome.svg](android-monochrome.svg) | Optional silhouette layer for themed Android launchers. The launcher supplies the tint. |
| [favicon.svg](favicon.svg) | Use the 16-unit SVG as the browser-tab master. For legacy ICO, include 16, 32 and 48 px frames. Export 16 and 32 px PNGs for browser fallbacks, 180 px from the iOS master for the touch icon, and 192 and 512 px from the square master if the web app manifest needs raster icons. |

Use sRGB. Review the diagonal joint at 100% on dark and light system surfaces. Rasterize each fallback directly from SVG at its target size. The 16 px favicon uses integer coordinates, so keep the viewBox aligned with the export canvas.

[Apple app icon guidance](https://developer.apple.com/design/human-interface-guidelines/app-icons/) and [Android adaptive icon guidance](https://developer.android.com/develop/ui/compose/system/icon_design_adaptive).
