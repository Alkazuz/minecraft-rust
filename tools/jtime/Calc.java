public class Calc {
    static float calculateCelestialAngle(long worldTime, float partialTicks) {
        int i = (int)(worldTime % 24000L);
        float f = ((float)i + partialTicks) / 24000.0F - 0.25F;
        if (f < 0.0F) ++f;
        if (f > 1.0F) --f;
        float f1 = 1.0F - (float)((Math.cos((double)f * Math.PI) + 1.0D) / 2.0D);
        f1 = f + (f1 - f) / 3.0F;
        return f1;
    }
    static float sunBrightness(long worldTime) {
        float f = calculateCelestialAngle(worldTime, 1.0F);
        float f1 = 1.0F - (float)(Math.cos((double)f * Math.PI * 2.0D) * 2.0D + 0.2D);
        f1 = Math.max(0f, Math.min(1f, f1));
        f1 = 1.0F - f1;
        return f1 * 0.8F + 0.2F;
    }
    public static void main(String[] a) {
        long[] times = {0, 1000, 6000, 12000, 13000, 18000, 23000, -6000, -18000};
        for (long t : times) {
            System.out.println(String.format("t=%7d cel=%.4f sun=%.4f", t, calculateCelestialAngle(t, 1.0F), sunBrightness(t)));
        }
    }
}
