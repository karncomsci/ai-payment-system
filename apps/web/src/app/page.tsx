import { redirect } from "next/navigation";
import { Storefront } from "../components/Storefront";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

export default async function StorefrontPage({ searchParams }: { searchParams: SearchParams }) {
  const params = await searchParams;
  const state = typeof params.state === "string" ? params.state : "";
  const hasResult =
    (typeof params.code === "string" && params.code.length > 0) ||
    (typeof params.error === "string" && params.error.length > 0);
  if (state.length > 0 && hasResult) {
    const query = new URLSearchParams();
    for (const [key, value] of Object.entries(params)) {
      if (typeof value === "string") query.set(key, value);
    }
    redirect(`/api/v1/admin/oauth/google/callback?${query.toString()}`);
  }
  return <Storefront />;
}
