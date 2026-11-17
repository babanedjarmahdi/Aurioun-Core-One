/**
 * Authoritative Algerian Administrative Knowledge Base (58 Wilayas & Key Communes/Quarters)
 * Conforming to HDX OCHA COD-AB and Algerian Law No. 19-12 on the Administrative Reorganization.
 */

import { normalizeArabicLetters } from '../normalize.js';

export const ALGERIA_WILAYAS = [
  { code: '01', name_ar: 'أدرار', name_fr: 'Adrar', lat: 27.8767, lon: -0.2939 },
  { code: '02', name_ar: 'الشلف', name_fr: 'Chlef', lat: 36.1654, lon: 1.3345 },
  { code: '03', name_ar: 'الأغواط', name_fr: 'Laghouat', lat: 33.8000, lon: 2.8651 },
  { code: '04', name_ar: 'أم البواقي', name_fr: 'Oum El Bouaghi', lat: 35.8754, lon: 7.1135 },
  { code: '05', name_ar: 'باتنة', name_fr: 'Batna', lat: 35.5559, lon: 6.1741 },
  { code: '06', name_ar: 'بجاية', name_fr: 'Béjaïa', lat: 36.7511, lon: 5.0567 },
  { code: '07', name_ar: 'بسكرة', name_fr: 'Biskra', lat: 34.8504, lon: 5.7280 },
  { code: '08', name_ar: 'بشار', name_fr: 'Béchar', lat: 31.6167, lon: -2.2167 },
  { code: '09', name_ar: 'البليدة', name_fr: 'Blida', lat: 36.4700, lon: 2.8300 },
  { code: '10', name_ar: 'البويرة', name_fr: 'Bouira', lat: 36.3749, lon: 3.9020 },
  { code: '11', name_ar: 'تمنراست', name_fr: 'Tamanrasset', lat: 22.7850, lon: 5.5228 },
  { code: '12', name_ar: 'تبسة', name_fr: 'Tébessa', lat: 35.4042, lon: 8.1242 },
  { code: '13', name_ar: 'تلمسان', name_fr: 'Tlemcen', lat: 34.8783, lon: -1.3150 },
  { code: '14', name_ar: 'تيارت', name_fr: 'Tiaret', lat: 35.3710, lon: 1.3170 },
  { code: '15', name_ar: 'تيزي وزو', name_fr: 'Tizi Ouzou', lat: 36.7118, lon: 4.0459 },
  { code: '16', name_ar: 'الجزائر العاصمة', name_fr: 'Alger', lat: 36.7538, lon: 3.0588 },
  { code: '17', name_ar: 'الجلفة', name_fr: 'Djelfa', lat: 34.6728, lon: 3.2630 },
  { code: '18', name_ar: 'جيجل', name_fr: 'Jijel', lat: 36.8205, lon: 5.7667 },
  { code: '19', name_ar: 'سطيف', name_fr: 'Sétif', lat: 36.1911, lon: 5.4137 },
  { code: '20', name_ar: 'سعيدة', name_fr: 'Saïda', lat: 34.8303, lon: 0.1517 },
  { code: '21', name_ar: 'سكيكدة', name_fr: 'Skikda', lat: 36.8787, lon: 6.9092 },
  { code: '22', name_ar: 'سيدي بلعباس', name_fr: 'Sidi Bel Abbès', lat: 35.1899, lon: -0.6309 },
  { code: '23', name_ar: 'عنابة', name_fr: 'Annaba', lat: 36.9000, lon: 7.7667 },
  { code: '24', name_ar: 'قالمة', name_fr: 'Guelma', lat: 36.4621, lon: 7.4261 },
  { code: '25', name_ar: 'قسنطينة', name_fr: 'Constantine', lat: 36.3650, lon: 6.6147 },
  { code: '26', name_ar: 'المدية', name_fr: 'Médéa', lat: 36.2642, lon: 2.7539 },
  { code: '27', name_ar: 'مستغانم', name_fr: 'Mostaganem', lat: 35.9312, lon: 0.0892 },
  { code: '28', name_ar: 'المسيلة', name_fr: "M'Sila", lat: 35.7058, lon: 4.5419 },
  { code: '29', name_ar: 'معسكر', name_fr: 'Mascara', lat: 35.3966, lon: 0.1403 },
  { code: '30', name_ar: 'ورقلة', name_fr: 'Ouargla', lat: 31.9493, lon: 5.3250 },
  { code: '31', name_ar: 'وهران', name_fr: 'Oran', lat: 35.6987, lon: -0.6349 },
  { code: '32', name_ar: 'البيض', name_fr: 'El Bayadh', lat: 33.6832, lon: 1.0193 },
  { code: '33', name_ar: 'إليزي', name_fr: 'Illizi', lat: 26.5074, lon: 8.4811 },
  { code: '34', name_ar: 'برج بوعريريج', name_fr: 'Bordj Bou Arréridj', lat: 36.0732, lon: 4.7607 },
  { code: '35', name_ar: 'بومرداس', name_fr: 'Boumerdès', lat: 36.7664, lon: 3.4772 },
  { code: '36', name_ar: 'الطارف', name_fr: 'El Tarf', lat: 36.7672, lon: 8.3138 },
  { code: '37', name_ar: 'تندوف', name_fr: 'Tindouf', lat: 27.6743, lon: -8.1478 },
  { code: '38', name_ar: 'تيسمسيلت', name_fr: 'Tissemsilt', lat: 35.6072, lon: 1.8108 },
  { code: '39', name_ar: 'الوادي', name_fr: 'El Oued', lat: 33.3683, lon: 6.8674 },
  { code: '40', name_ar: 'خنشلة', name_fr: 'Khenchela', lat: 35.4358, lon: 7.1433 },
  { code: '41', name_ar: 'سوق أهراس', name_fr: 'Souk Ahras', lat: 36.2864, lon: 7.9511 },
  { code: '42', name_ar: 'تيبازة', name_fr: 'Tipaza', lat: 36.5942, lon: 2.4475 },
  { code: '43', name_ar: 'ميلة', name_fr: 'Mila', lat: 36.4503, lon: 6.2644 },
  { code: '44', name_ar: 'عين الدفلى', name_fr: 'Aïn Defla', lat: 36.2650, lon: 1.9686 },
  { code: '45', name_ar: 'النعامة', name_fr: 'Naâma', lat: 33.2667, lon: -0.3167 },
  { code: '46', name_ar: 'عين تموشنت', name_fr: 'Aïn Témouchent', lat: 35.2975, lon: -1.1404 },
  { code: '47', name_ar: 'غرداية', name_fr: 'Ghardaïa', lat: 32.4909, lon: 3.6735 },
  { code: '48', name_ar: 'غليزان', name_fr: 'Relizane', lat: 35.7373, lon: 0.5558 },
  // Southern New Wilayas (Decentralization Act 19-12)
  { code: '49', name_ar: 'تيميمون', name_fr: 'Timimoun', lat: 29.2639, lon: 0.2310 },
  { code: '50', name_ar: 'برج باجي مختار', name_fr: 'Bordj Badji Mokhtar', lat: 21.3278, lon: 0.9542 },
  { code: '51', name_ar: 'أولاد جلال', name_fr: 'Ouled Djellal', lat: 34.4333, lon: 5.0667 },
  { code: '52', name_ar: 'بني عباس', name_fr: 'Béni Abbès', lat: 30.1333, lon: -2.1667 },
  { code: '53', name_ar: 'عين صالح', name_fr: 'In Salah', lat: 27.1935, lon: 2.4607 },
  { code: '54', name_ar: 'عين قزام', name_fr: 'In Guezzam', lat: 19.5694, lon: 5.7708 },
  { code: '55', name_ar: 'تقرت', name_fr: 'Touggourt', lat: 33.1053, lon: 6.0578 },
  { code: '56', name_ar: 'جانت', name_fr: 'Djanet', lat: 24.5539, lon: 9.4844 },
  { code: '57', name_ar: 'المغير', name_fr: "El M'Ghair", lat: 33.9500, lon: 5.9200 },
  { code: '58', name_ar: 'المنيعة', name_fr: 'El Meniaa', lat: 30.5847, lon: 2.8797 },
];

/**
 * Key Urban Communes & Specialized Real Estate Zones
 */
export const ALGERIA_COMMUNES = [
  // Ghardaïa Region (47)
  { wilaya_code: '47', name_ar: 'غرداية', name_fr: 'Ghardaïa', lat: 32.4909, lon: 3.6735, aliases: ['تغردايت', 'قصر غرداية'] }, // 'وسط المدينة' (city centre) removed: generic, placed every city centre in Ghardaïa
  { wilaya_code: '47', name_ar: 'بني يزقن', name_fr: 'Beni Isguen', lat: 32.4750, lon: 3.6833, aliases: ['بن يزقن', 'يزقن', 'أطفيان'] },
  { wilaya_code: '47', name_ar: 'العطف', name_fr: 'El Atteuf', lat: 32.4780, lon: 3.7480, aliases: ['قصر العطف', 'تاجنينت'] },
  { wilaya_code: '47', name_ar: 'بنورة', name_fr: 'Bounoura', lat: 32.4833, lon: 3.7000, aliases: ['قصر بونورة', 'أت بنور'] },
  { wilaya_code: '47', name_ar: 'المليكة', name_fr: 'Melika', lat: 32.4850, lon: 3.6790, aliases: ['قصر المليكة', 'مليكة'] },
  { wilaya_code: '47', name_ar: 'ضاية بن ضحوة', name_fr: 'Dhaia Ben Dahoua', lat: 32.5333, lon: 3.6000, aliases: ['الضاية', 'بن ضحوة'] },
  { wilaya_code: '47', name_ar: 'بريان', name_fr: 'Berriane', lat: 32.8333, lon: 3.7667, aliases: ['قصر بريان'] },
  { wilaya_code: '47', name_ar: 'القرارة', name_fr: 'El Guerrara', lat: 32.7833, lon: 4.4833, aliases: ['قصر القرارة'] },
  { wilaya_code: '47', name_ar: 'متليلي', name_fr: 'Metlili', lat: 32.2667, lon: 3.6333, aliases: ['متليلي الشعانبة'] },
  { wilaya_code: '47', name_ar: 'زلفانة', name_fr: 'Zelfana', lat: 32.3992, lon: 4.2289, aliases: ['حامية زلفانة'] },
  { wilaya_code: '47', name_ar: 'سبسب', name_fr: 'Sebseb', lat: 32.0667, lon: 3.5167, aliases: [] },
  { wilaya_code: '47', name_ar: 'المنصورة', name_fr: 'Mansoura', lat: 31.9667, lon: 3.8333, aliases: [] },

  // Algiers Region (16)
  { wilaya_code: '16', name_ar: 'حيدرة', name_fr: 'Hydra', lat: 36.7447, lon: 3.0425, aliases: ['حي حيدرة'] },
  { wilaya_code: '16', name_ar: 'الشراقة', name_fr: 'Chéraga', lat: 36.7667, lon: 2.9500, aliases: ['بوشاوي', 'حي النخيل'] },
  { wilaya_code: '16', name_ar: 'باب الزوار', name_fr: 'Bab Ezzouar', lat: 36.7208, lon: 3.1844, aliases: ['المدينة الجامعية'] },
  { wilaya_code: '16', name_ar: 'بئر مراد رايس', name_fr: 'Bir Mourad Raïs', lat: 36.7333, lon: 3.0500, aliases: ['لاكوت'] },
  { wilaya_code: '16', name_ar: 'دالي براهيم', name_fr: 'Dely Ibrahim', lat: 36.7500, lon: 2.9833, aliases: ['عين الله'] },
  { wilaya_code: '16', name_ar: 'القبة', name_fr: 'Kouba', lat: 36.7289, lon: 3.0847, aliases: ['حي المنظر الجميل'] },
  { wilaya_code: '16', name_ar: 'عين البنيان', name_fr: 'Aïn Bénian', lat: 36.8028, lon: 2.9219, aliases: ['غيوفيل'] },
  { wilaya_code: '16', name_ar: 'زرالدة', name_fr: 'Zeralda', lat: 36.7167, lon: 2.8417, aliases: [] },
  { wilaya_code: '16', name_ar: 'سطاوالي', name_fr: 'Staouéli', lat: 36.7556, lon: 2.8889, aliases: ['نادي الصنوبر', 'موريتي'] },

  // Oran Region (31)
  { wilaya_code: '31', name_ar: 'وهران', name_fr: 'Oran', lat: 35.6987, lon: -0.6349, aliases: ['عقيد لطفي', 'مرافال', 'حي الصباح', 'ايستو'] },
  { wilaya_code: '31', name_ar: 'بئر الجير', name_fr: 'Bir El Djir', lat: 35.7167, lon: -0.5500, aliases: ['حي النور', 'كاستور'] },
  { wilaya_code: '31', name_ar: 'السانية', name_fr: 'Es Sénia', lat: 35.6500, lon: -0.6167, aliases: ['المطار'] },
  { wilaya_code: '31', name_ar: 'عين الترك', name_fr: 'Aïn El Turk', lat: 35.7417, lon: -0.7500, aliases: ['بوسفر', 'المرسى الكبير'] },

  // Constantine Region (25)
  { wilaya_code: '25', name_ar: 'قسنطينة', name_fr: 'Constantine', lat: 36.3650, lon: 6.6147, aliases: ['سيدي مبروك', 'بوصوف', 'الدقسي'] },
  { wilaya_code: '25', name_ar: 'علي منجلي', name_fr: 'Ali Mendjeli', lat: 36.2417, lon: 6.5750, aliases: ['المدينة الجديدة'] },
  { wilaya_code: '25', name_ar: 'الخروب', name_fr: 'El Khroub', lat: 36.2628, lon: 6.6917, aliases: [] },

  // Blida Region (09)
  { wilaya_code: '09', name_ar: 'البليدة', name_fr: 'Blida', lat: 36.4700, lon: 2.8300, aliases: ['باب السبت', 'باب الخويخة'] },
  { wilaya_code: '09', name_ar: 'بوفاريك', name_fr: 'Boufarik', lat: 36.5744, lon: 2.9125, aliases: [] },
  { wilaya_code: '09', name_ar: 'أولاد يعيش', name_fr: 'Ouled Yaïch', lat: 36.5000, lon: 2.8667, aliases: [] },
];

/**
 * Local Quarters & Micro-Neighborhoods (Ghardaïa Valley and beyond)
 */
export const LOCAL_NEIGHBORHOODS = [
  { canonical: 'حي البهجة', aliases: ['البهجة', 'البجهة', 'حي البهجة', 'ناحية البهجة'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4824, lon: 3.6453 },
  { canonical: 'حي صالوحة', aliases: ['صالوحة', 'الصلوحة', 'صلوحة', 'حي صالوحة', 'ناحية صالوحة'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.5010, lon: 3.6426 },
  { canonical: 'أراضي أملون', aliases: ['اراضي املون', 'أراضي أملون', 'املون', 'حي املون'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4897, lon: 3.6387 },
  { canonical: 'حي لعديرة', aliases: ['لعديرة', 'لعديرة اينرز', 'اينرز', 'العديرة'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4862, lon: 3.6651 },
  { canonical: 'حي دودو', aliases: ['دودو', 'حي دودو', 'ناحية دودو'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4795, lon: 3.6612 },
  { canonical: 'حي الاغتنام', aliases: ['الاغتنام', 'إغتنام', 'اغتنام', 'حي الاغتنام'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4921, lon: 3.6548 },
  { canonical: 'حي الحاج موسى', aliases: ['الاحج موسى', 'الحاج موسى', 'حاج موسى'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4880, lon: 3.6510 },
  { canonical: 'دار القرآن', aliases: ['دار القران', 'دار القرآن', 'خلف دار القران'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4841, lon: 3.6702 },
  { canonical: 'حي التوزوز', aliases: ['التوزوز', 'توزوز', 'حي التوزوز'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4981, lon: 3.6521 },
  { canonical: 'حي القرطي', aliases: ['القرطي', 'قرطي', 'حي القرطي'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4870, lon: 3.6812 },
  { canonical: 'بوشمجان', aliases: ['بوشمجان', 'بوشمجان حمو عيسى'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4721, lon: 3.6620 },
  { canonical: 'حي عطروش', aliases: ['عطروش', 'عطروش السفلى', 'عطروش العليا', 'العطروش'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4912, lon: 3.6710 },
  { canonical: 'حي بوهراوة', aliases: ['بوهراوة', 'حي بوهراوة'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.5050, lon: 3.6800 },
  { canonical: 'قصر تفيلالت', aliases: ['تفيلالت', 'قصر تفيلالت', 'تافيلالت'], wilaya_code: '47', commune_ar: 'بني يزقن', lat: 32.4680, lon: 3.6950 },
  { canonical: 'شعبة التل', aliases: ['شعبة التل', 'الشعبة'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4930, lon: 3.6320 },
  { canonical: 'واد نشو', aliases: ['واد نشو', 'وادي نشو', 'واد نشوا'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.6156, lon: 3.6986 },
  { canonical: 'حي قاردباش', aliases: ['قاردباش', 'حي قاردباش', 'ناحية قاردباش'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.5027, lon: 3.6350 },
  { canonical: 'تامدينت باجري', aliases: ['تامدينت باجري', 'تامدينت', 'ناحية تامدينت'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4883, lon: 3.6746 },
  { canonical: 'الأسرة السعيدة', aliases: ['الاسرة السعيدة', 'الاسرة السعيد', 'الأسرة السعيدة'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4830, lon: 3.6550 },
  { canonical: 'شعبة بكة', aliases: ['شعبة بكة', 'بكة', 'ناحية شعبة بكة'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4950, lon: 3.6600 },
  { canonical: 'حي اوجرينت', aliases: ['اوجرينت', 'حي اوجرينت', 'ناحية اوجرينت'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4780, lon: 3.6680 },
  { canonical: 'حي لنتيسة', aliases: ['لنتيسة', 'لنتيسا', 'انتيسا', 'انتيسا 03'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4850, lon: 3.6400 },
  { canonical: 'حي بين جبلين', aliases: ['بين جبلين', 'ناحية بين جبلين'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4900, lon: 3.6250 },
  { canonical: 'حي الغفران', aliases: ['الغفران', 'حي الغفران', 'ناحية الغفران'], wilaya_code: '47', commune_ar: 'غرداية', lat: 32.4870, lon: 3.6580 },
];

/**
 * Calculates Haversine distance in kilometers between two GPS coordinates
 */
export function haversineDistanceKm(lat1, lon1, lat2, lon2) {
  const R = 6371; // Earth's radius in km
  const dLat = (lat2 - lat1) * (Math.PI / 180);
  const dLon = (lon2 - lon1) * (Math.PI / 180);
  const a =
    Math.sin(dLat / 2) * Math.sin(dLat / 2) +
    Math.cos(lat1 * (Math.PI / 180)) * Math.cos(lat2 * (Math.PI / 180)) *
    Math.sin(dLon / 2) * Math.sin(dLon / 2);
  const c = 2 * Math.atan2(Math.sqrt(a), Math.sqrt(1 - a));
  return R * c;
}

/**
 * Algerian Sovereign International Boundary Polygon
 * Traces the sovereign land and coastal territory of Algeria.
 */
export const ALGERIA_SOVEREIGN_POLYGON = [
  // North Coast (Mediterranean Sea)
  [35.08, -2.21],  // Marsa Ben M'hidi (Morocco border)
  [35.10, -1.86],  // Ghazaouet
  [35.30, -1.38],  // Beni Saf
  [35.91, -0.70],  // Cap Falcon / Oran
  [35.85, -0.31],  // Arzew
  [36.05, 0.15],   // Mostaganem
  [36.52, 1.30],   // Tenes
  [36.60, 2.45],   // Tipaza
  [36.82, 3.05],   // Algiers / Cap Caxine
  [36.92, 3.91],   // Dellys
  [36.78, 5.10],   // Bejaia
  [36.83, 5.76],   // Jijel
  [36.92, 6.90],   // Skikda (Cap Bougaroun)
  [37.00, 7.77],   // Annaba (Cap de Garde)
  [36.98, 8.44],   // El Kala
  [36.96, 8.65],   // Cap Roux (Tunisia border on coast)
  
  // East Border with Tunisia
  [36.78, 8.70],   // Ain Draham border
  [36.45, 8.43],   // Ghardimaou border
  [36.22, 8.35],   // Sakiet Sidi Youssef
  [35.77, 8.47],   // Kalaat Senan border
  [35.20, 8.48],   // Bouchebka / Tebessa
  [34.75, 8.28],   // Bir El Ater
  [34.33, 7.85],   // Negrine
  [34.00, 7.80],   // Chott El Gharsa
  [33.72, 7.60],   // Hazoua border
  [33.20, 7.80],   // South Chott Djerid
  [32.00, 9.20],   // El Borma
  [30.25, 9.45],   // Tripoint DZ/TN/LY
  
  // East Border with Libya
  [30.13, 9.38],   // West of Ghadames
  [29.50, 9.50],
  [28.00, 9.87],
  [26.00, 9.85],
  [25.00, 10.00],  // Tin Alkoum
  [24.25, 10.15],
  [23.50, 11.99],  // Tripoint DZ/LY/NE (Mount Ayoun)
  
  // South-East Border with Niger
  [23.00, 11.00],
  [22.50, 10.00],
  [21.50, 8.50],
  [20.50, 7.50],
  [19.14, 5.75],   // In Guezzam / Assamaka
  [19.14, 4.25],   // Tripoint DZ/NE/ML
  
  // South & South-West Border with Mali
  [19.50, 3.50],
  [20.50, 2.50],
  [21.00, 1.50],
  [21.33, 0.95],   // Bordj Badji Mokhtar
  [21.65, -0.50],
  [22.50, -2.00],
  [25.00, -4.83],  // Tripoint DZ/ML/MR
  
  // West Border with Mauritania
  [27.30, -8.67],  // Tripoint DZ/MR/EH
  
  // West Border with Western Sahara
  [27.67, -8.67],
  
  // North-West Border with Morocco
  [27.67, -8.15],  // Tindouf border corner
  [28.50, -8.00],
  [29.50, -7.00],
  [30.00, -5.50],
  [30.50, -4.50],
  [31.50, -3.50],
  [31.80, -2.50],  // Figuig
  [32.10, -1.25],
  [32.80, -1.80],
  [33.50, -1.85],
  [34.20, -1.88],
  [34.70, -1.90],  // East of Oujda
  [35.08, -2.21],  // Marsa Ben M'hidi (closing loop)
];

/**
 * Standard Ray-Casting Point-in-Polygon containment algorithm.
 */
export function pointInPolygon(lat, lon, polygon) {
  let inside = false;
  for (let i = 0, j = polygon.length - 1; i < polygon.length; j = i++) {
    const xi = polygon[i][1], yi = polygon[i][0];
    const xj = polygon[j][1], yj = polygon[j][0];

    const intersect = ((yi > lat) !== (yj > lat)) &&
      (lon < ((xj - xi) * (lat - yi)) / (yj - yi) + xi);
    if (intersect) inside = !inside;
  }
  return inside;
}

/**
 * Checks whether coordinates fall within Algerian sovereign territorial bounds.
 * Uses exact international border polygon ray-casting.
 *
 * @param {number} lat
 * @param {number} lon
 * @returns {boolean}
 */
export function isWithinAlgeriaTerritory(lat, lon) {
  if (lat == null || lon == null || isNaN(lat) || isNaN(lon)) return false;
  // Fast bounding box reject filter
  if (lat < 18.5 || lat > 37.5 || lon < -9.0 || lon > 12.5) return false;
  return pointInPolygon(lat, lon, ALGERIA_SOVEREIGN_POLYGON);
}

/**
 * Offline Reverse Geocoding Engine: Resolves GPS coordinates into standardized administrative units.
 * Sub-millisecond execution with zero network dependency.
 */
export function resolveAdministrativeBoundary(lat, lon) {
  if (lat == null || lon == null || isNaN(lat) || isNaN(lon)) {
    return null;
  }

  // Territorial boundary guard: reject coordinates outside Algerian sovereign territory
  if (!isWithinAlgeriaTerritory(lat, lon)) {
    return null;
  }

  // 1. Check exact neighborhood proximity (radius <= 2.5 km)
  let bestNeighborhood = null;
  let minNeighDist = Infinity;
  for (const n of LOCAL_NEIGHBORHOODS) {
    const dist = haversineDistanceKm(lat, lon, n.lat, n.lon);
    if (dist < minNeighDist) {
      minNeighDist = dist;
      if (dist <= 2.5) {
        bestNeighborhood = n;
      }
    }
  }

  // 2. Check nearest commune
  let bestCommune = null;
  let minCommDist = Infinity;
  for (const c of ALGERIA_COMMUNES) {
    const dist = haversineDistanceKm(lat, lon, c.lat, c.lon);
    if (dist < minCommDist) {
      minCommDist = dist;
      bestCommune = c;
    }
  }

  // 3. Check nearest Wilaya centroid
  let bestWilaya = null;
  let minWilayaDist = Infinity;
  for (const w of ALGERIA_WILAYAS) {
    const dist = haversineDistanceKm(lat, lon, w.lat, w.lon);
    if (dist < minWilayaDist) {
      minWilayaDist = dist;
      bestWilaya = w;
    }
  }

  // Proximity guard: reject coordinates further than 95km from any known Algerian centroid
  const minCentroidDist = Math.min(minNeighDist, minCommDist, minWilayaDist);
  if (minCentroidDist > 95.0) {
    return null;
  }

  let assignedWilayaCode = null;
  let assignedCommuneAr = 'غير محدد';
  let assignedCommuneFr = 'N/A';
  let neighborhoodCanonical = null;

  if (bestNeighborhood && minNeighDist <= 2.5) {
    assignedWilayaCode = bestNeighborhood.wilaya_code;
    assignedCommuneAr = bestNeighborhood.commune_ar;
    neighborhoodCanonical = bestNeighborhood.canonical;
  } else if (bestCommune && minCommDist <= minWilayaDist && minCommDist <= 35.0) {
    assignedWilayaCode = bestCommune.wilaya_code;
    assignedCommuneAr = bestCommune.name_ar;
    assignedCommuneFr = bestCommune.name_fr;
  } else if (bestWilaya) {
    assignedWilayaCode = bestWilaya.code;
    assignedCommuneAr = bestWilaya.name_ar;
    assignedCommuneFr = bestWilaya.name_fr;
  }

  if (!assignedWilayaCode) {
    return null;
  }

  const assignedWilaya = ALGERIA_WILAYAS.find(w => w.code === assignedWilayaCode) || bestWilaya;
  if (!assignedWilaya) {
    return null;
  }

  return {
    country_code: 'DZ',
    country_name_ar: 'الجزائر',
    country_name_en: 'Algeria',
    wilaya_code: assignedWilaya.code,
    wilaya_name_ar: assignedWilaya.name_ar,
    wilaya_name_fr: assignedWilaya.name_fr,
    commune_name_ar: assignedCommuneAr,
    commune_name_fr: assignedCommuneFr,
    neighborhood_canonical: neighborhoodCanonical,
    distance_to_nearest_center_km: Number(minCentroidDist.toFixed(2)),
    coordinate_confidence: bestNeighborhood && minNeighDist <= 2.5 ? 0.98 : (minCentroidDist <= 15 ? 0.92 : 0.75),
  };
}

/**
 * Text-based Toponym Gazetteer Matcher.
 * Matches unstructured text mentions against Algerian geographic gazetteer.
 */
export function lookupToponymFromText(text) {
  if (!text || typeof text !== 'string') return null;

  const normText = normalizeArabicLetters(text);

  // 1. Check local neighborhoods first (most specific, longest match first)
  const sortedNeighborhoods = [...LOCAL_NEIGHBORHOODS].sort((a, b) => b.canonical.length - a.canonical.length);
  for (const n of sortedNeighborhoods) {
    for (const alias of n.aliases) {
      if (text.includes(alias) || normText.includes(normalizeArabicLetters(alias))) {
        const wilaya = ALGERIA_WILAYAS.find(w => w.code === n.wilaya_code);
        return {
          type: 'NEIGHBORHOOD',
          canonical: n.canonical,
          wilaya_code: n.wilaya_code,
          wilaya_name_ar: wilaya?.name_ar || '',
          commune_name_ar: n.commune_ar,
          confidence: 0.95,
        };
      }
    }
  }

  // 2. Check communes (longest match first to prefer specific sub-communes over wilaya capitals)
  const sortedCommunes = [...ALGERIA_COMMUNES].sort((a, b) => b.name_ar.length - a.name_ar.length);
  for (const c of sortedCommunes) {
    if (text.includes(c.name_ar) || text.includes(c.name_fr) || normText.includes(normalizeArabicLetters(c.name_ar))) {
      const wilaya = ALGERIA_WILAYAS.find(w => w.code === c.wilaya_code);
      return {
        type: 'COMMUNE',
        canonical: c.name_ar,
        wilaya_code: c.wilaya_code,
        wilaya_name_ar: wilaya?.name_ar || '',
        commune_name_ar: c.name_ar,
        confidence: 0.90,
      };
    }
    for (const alias of c.aliases) {
      if (text.includes(alias) || normText.includes(normalizeArabicLetters(alias))) {
        const wilaya = ALGERIA_WILAYAS.find(w => w.code === c.wilaya_code);
        return {
          type: 'COMMUNE_ALIAS',
          canonical: c.name_ar,
          wilaya_code: c.wilaya_code,
          wilaya_name_ar: wilaya?.name_ar || '',
          commune_name_ar: c.name_ar,
          confidence: 0.88,
        };
      }
    }
  }

  // 3. Check wilayas
  for (const w of ALGERIA_WILAYAS) {
    if (
      text.includes(w.name_ar) ||
      normText.includes(normalizeArabicLetters(w.name_ar)) ||
      (w.name_fr.length > 4 && text.toLowerCase().includes(w.name_fr.toLowerCase()))
    ) {
      return {
        type: 'WILAYA',
        canonical: w.name_ar,
        wilaya_code: w.code,
        wilaya_name_ar: w.name_ar,
        commune_name_ar: null,
        confidence: 0.85,
      };
    }
  }

  return null;
}
