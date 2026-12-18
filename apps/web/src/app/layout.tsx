import type { Metadata } from "next";
import type { ReactNode } from "react";
import "./globals.css";

export const metadata: Metadata = {
  title: "Saidee Store",
  description: "Shop clothing at Saidee Store.",
};

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="th">
      {/* Browser extensions can add attributes to <body> before hydration. */}
      <body className="min-h-screen bg-loom-paper font-sans text-loom-ink" suppressHydrationWarning>
        {children}
      </body>
    </html>
  );
}
