import type { Metadata } from "next";
import type { ReactNode } from "react";
import "./globals.css";

export const metadata: Metadata = {
  title: "LOOM · ร้านเสื้อผ้า",
  description: "ร้านเสื้อผ้า LOOM",
};

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="th">
      <body className="min-h-screen bg-loom-paper font-sans text-loom-ink">
        {children}
      </body>
    </html>
  );
}
