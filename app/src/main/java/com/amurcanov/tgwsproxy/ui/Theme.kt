package com.amurcanov.tgwsproxy.ui

import android.os.Build
import android.app.Activity
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalView
import androidx.core.view.WindowCompat

import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

// ═══ System Font Family ═══
val AppFontFamily = FontFamily.Default

// ═══ Типография ═══
val TgWsProxyTypography = Typography(
    displayLarge = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Bold, fontSize = 57.sp, lineHeight = 64.sp),
    displayMedium = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Bold, fontSize = 45.sp, lineHeight = 52.sp),
    displaySmall = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Bold, fontSize = 36.sp, lineHeight = 44.sp),
    headlineLarge = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.SemiBold, fontSize = 32.sp, lineHeight = 40.sp),
    headlineMedium = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.SemiBold, fontSize = 28.sp, lineHeight = 36.sp),
    headlineSmall = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.SemiBold, fontSize = 24.sp, lineHeight = 32.sp),
    titleLarge = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.SemiBold, fontSize = 22.sp, lineHeight = 28.sp),
    titleMedium = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.SemiBold, fontSize = 16.sp, lineHeight = 24.sp, letterSpacing = 0.15.sp),
    titleSmall = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Medium, fontSize = 14.sp, lineHeight = 20.sp, letterSpacing = 0.1.sp),
    bodyLarge = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Normal, fontSize = 16.sp, lineHeight = 24.sp, letterSpacing = 0.5.sp),
    bodyMedium = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Normal, fontSize = 14.sp, lineHeight = 20.sp, letterSpacing = 0.25.sp),
    bodySmall = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Normal, fontSize = 12.sp, lineHeight = 16.sp, letterSpacing = 0.4.sp),
    labelLarge = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Medium, fontSize = 14.sp, lineHeight = 20.sp, letterSpacing = 0.1.sp),
    labelMedium = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Medium, fontSize = 12.sp, lineHeight = 16.sp, letterSpacing = 0.5.sp),
    labelSmall = TextStyle(fontFamily = AppFontFamily, fontWeight = FontWeight.Medium, fontSize = 11.sp, lineHeight = 16.sp, letterSpacing = 0.5.sp),
)

// AeroLink palette; preserve the system/light/dark appearance selector.
private val LightColorScheme = lightColorScheme(
    primary = Color(0xFF365400),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFD9FCB1),
    onPrimaryContainer = Color(0xFF142300),
    secondary = Color(0xFF4B6140),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFE3EDD9),
    onSecondaryContainer = Color(0xFF172812),
    tertiary = Color(0xFF4B5B4C),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFDCE8DA),
    onTertiaryContainer = Color(0xFF19251A),
    background = Color(0xFFF3F6F1),
    onBackground = Color(0xFF0D1210),
    surface = Color(0xFFF8FAF7),
    onSurface = Color(0xFF0D1210),
    surfaceVariant = Color(0xFFE3EAE2),
    onSurfaceVariant = Color(0xFF3E4C40),
    surfaceContainer = Color(0xFFEAF0E8),
    surfaceContainerHigh = Color(0xFFE3EAE2),
    surfaceContainerHighest = Color(0xFFDCE5DB),
    outline = Color(0xFF637264),
    outlineVariant = Color(0xFFC2CEC1),
    inverseSurface = Color(0xFF263029),
    inverseOnSurface = Color(0xFFE8ECE7),
    inversePrimary = Color(0xFFA6FF3D),
    surfaceTint = Color(0xFF365400),
)

private val DarkColorScheme = darkColorScheme(
    primary = Color(0xFFA6FF3D),
    onPrimary = Color(0xFF182800),
    primaryContainer = Color(0xFF30491D),
    onPrimaryContainer = Color(0xFFD9FCB1),
    secondary = Color(0xFFC0D2B7),
    onSecondary = Color(0xFF22301E),
    secondaryContainer = Color(0xFF293729),
    onSecondaryContainer = Color(0xFFE3EDD9),
    tertiary = Color(0xFFB6CAB7),
    onTertiary = Color(0xFF203322),
    tertiaryContainer = Color(0xFF334638),
    onTertiaryContainer = Color(0xFFDCE8DA),
    background = Color(0xFF0D1210),
    onBackground = Color(0xFFE8ECE7),
    surface = Color(0xFF141C17),
    onSurface = Color(0xFFE8ECE7),
    surfaceVariant = Color(0xFF263029),
    onSurfaceVariant = Color(0xFFC2CEC1),
    surfaceContainer = Color(0xFF1A231D),
    surfaceContainerHigh = Color(0xFF222D25),
    surfaceContainerHighest = Color(0xFF2B392E),
    outline = Color(0xFF8C9B89),
    outlineVariant = Color(0xFF435347),
    inverseSurface = Color(0xFFE8ECE7),
    inverseOnSurface = Color(0xFF18231C),
    inversePrimary = Color(0xFF365400),
    surfaceTint = Color(0xFFA6FF3D),
)

// ═══ Расширенные цвета для кастомных элементов ═══
object AppColors {
    val connected = Color(0xFF4CAF50)
    val connectedContainer = Color(0xFF4CAF50).copy(alpha = 0.12f)
    val onConnected = Color(0xFF1B5E20)

    val connectedDark = Color(0xFF81C784)
    val connectedContainerDark = Color(0xFF81C784).copy(alpha = 0.15f)
    val onConnectedDark = Color(0xFFC8E6C9)

    val warning = Color(0xFFFFA726)
    val warningDark = Color(0xFFFFCC80)

    val terminalBg = Color(0xFF18211A)
    val terminalBgDark = Color(0xFF0D1210)
    val terminalText = Color(0xFFE0E0E0)
    val terminalGreen = Color(0xFF4CAF50)
    val terminalBlue = Color(0xFFC2CEC1)
    val terminalRed = Color(0xFFEF5350)
    val terminalOrange = Color(0xFFFF7043)
    val terminalYellow = Color(0xFFFFC107)
    val terminalCounter = Color(0xFFA6FF3D)

    val github = Color(0xFF24292E)
    val githubDark = Color(0xFF293729)

    val donate = Color(0xFF365400)
}

@Composable
fun TgWsProxyTheme(
    themeMode: String = "system",
    content: @Composable () -> Unit
) {
    val darkTheme = when (themeMode) {
        "dark" -> true
        "light" -> false
        else -> isSystemInDarkTheme()
    }

    val colorScheme = if (darkTheme) DarkColorScheme else LightColorScheme
    val view = LocalView.current

    if (!view.isInEditMode) {
        SideEffect {
            val window = (view.context as Activity).window
            val navigationBarColor = if (darkTheme) {
                Color.Transparent
            } else {
                lerp(colorScheme.background, colorScheme.surface, 0.55f)
            }
            @Suppress("DEPRECATION")
            window.statusBarColor = Color.Transparent.toArgb()
            @Suppress("DEPRECATION")
            window.navigationBarColor = navigationBarColor.toArgb()
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                @Suppress("DEPRECATION")
                window.isNavigationBarContrastEnforced = false
                @Suppress("DEPRECATION")
                window.isStatusBarContrastEnforced = false
            }
            WindowCompat.getInsetsController(window, view).apply {
                isAppearanceLightStatusBars = !darkTheme
                isAppearanceLightNavigationBars = !darkTheme
            }
        }
    }

    MaterialTheme(
        colorScheme = colorScheme,
        typography = TgWsProxyTypography,
        content = content
    )
}
